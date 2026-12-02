use std::{
    error::Error,
    sync::mpsc::{self, SyncSender},
    thread,
};
use symphonia::core::{
    codecs::{audio::AudioDecoderOptions, CodecParameters},
    errors::Error as SymphoniaError,
    formats::{probe::Hint, FormatOptions},
    io::MediaSourceStream,
    meta::MetadataOptions,
};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

/// Decoded audio: interleaved 16-bit samples at the source sample rate.
pub struct Decoded {
    pub channels: usize,
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

impl Decoded {
    pub fn duration_seconds(&self) -> f32 {
        if self.channels == 0 || self.sample_rate == 0 {
            return 0.0;
        }
        self.samples.len() as f32 / (self.channels as f32 * self.sample_rate as f32)
    }
}

fn is_riff_wave(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

/// Native WAV decode via hound — byte-exact with the pre-0.7 pipeline (the
/// symphonia RIFF reader loses most packets on these files). All bit depths
/// are normalized into the 16-bit domain.
fn decode_wav(bytes: &[u8]) -> Result<Decoded, Box<dyn Error>> {
    let mut reader = hound::WavReader::new(std::io::Cursor::new(bytes))?;
    let spec = reader.spec();
    let mut samples = Vec::new();
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for s in reader.samples::<f32>() {
                samples.push((s? * 32767.0).clamp(-32768.0, 32767.0) as i16);
            }
        }
        hound::SampleFormat::Int => {
            let bits = spec.bits_per_sample.max(1);
            // hound's samples::<i32> spans ±2^(bits-1); scale into ±2^15.
            let scale = 32768.0_f32 / (1u64 << (bits - 1)) as f32;
            for s in reader.samples::<i32>() {
                samples.push((s? as f32 * scale).clamp(-32768.0, 32767.0) as i16);
            }
        }
    }
    Ok(Decoded {
        channels: spec.channels as usize,
        sample_rate: spec.sample_rate,
        samples,
    })
}

/// Decode any supported format (WAV, MP3, FLAC, OGG/Vorbis, M4A/AAC, AIFF)
/// by content probing, not file extension. Native WAVs take the exact hound
/// path; everything else goes through symphonia. Decoded samples are
/// converted to interleaved 16-bit regardless of the source sample format.
pub fn decode(bytes: &[u8]) -> Result<Decoded, Box<dyn Error>> {
    if is_riff_wave(bytes) {
        return decode_wav(bytes);
    }
    let source = MediaSourceStream::new(
        Box::new(std::io::Cursor::new(bytes.to_vec())),
        Default::default(),
    );
    let mut format = symphonia::default::get_probe().probe(
        &Hint::new(),
        source,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.as_ref().is_some_and(|p| p.is_audio()))
        .ok_or("No audio track found")?;
    let CodecParameters::Audio(params) = track.codec_params.as_ref().expect("checked") else {
        unreachable!("filtered above")
    };
    let track_id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default())?;
    let mut samples = Vec::new();
    let mut spec = None;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            // End of stream, or a chained stream we do not continue.
            Ok(None) => break,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => break,
            Err(e) => return Err(e.to_string().into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // Skip damaged packets; a short clipping sound is still usable.
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(e.to_string().into()),
        };
        spec = Some(decoded.spec().clone());
        decoded.copy_to_vec_interleaved(&mut samples);
    }
    let spec = spec.ok_or("No audio samples decoded")?;
    Ok(Decoded {
        channels: spec.channels().count(),
        sample_rate: spec.rate(),
        samples,
    })
}

/// Decode any supported input and write a 16-bit PCM WAV scaled to `volume`
/// (0-100). PlaySoundW only accepts WAV, so every format funnels through
/// here; clips with more than two channels are downmixed to stereo.
pub fn scaled_wav(bytes: &[u8], volume: u32) -> Result<Vec<u8>, Box<dyn Error>> {
    let decoded = decode(bytes)?;
    let gain = volume.min(100) as f32 / 100.0;
    let scale = |sample: f32| -> i16 {
        (sample / 32768.0 * gain * 32767.0).clamp(-32768.0, 32767.0) as i16
    };
    let channels = decoded.channels.clamp(1, 2);
    let mut output = std::io::Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(
            &mut output,
            hound::WavSpec {
                channels: channels as u16,
                sample_rate: decoded.sample_rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        if decoded.channels <= 2 {
            for sample in &decoded.samples {
                writer.write_sample(scale(*sample as f32))?;
            }
        } else {
            // Downmix surround clips to identical L/R channels.
            for frame in decoded.samples.chunks(decoded.channels) {
                let average =
                    frame.iter().map(|&s| s as f32).sum::<f32>() / frame.len() as f32;
                let mixed = scale(average);
                writer.write_sample(mixed)?;
                writer.write_sample(mixed)?;
            }
        }
        writer.finalize()?;
    }
    Ok(output.into_inner())
}

pub struct Audio(SyncSender<(usize, u32)>);

impl Audio {
    /// Start the playback thread. If the thread cannot be spawned the
    /// sender still works but nothing consumes it, so tap sounds become
    /// silent no-ops instead of aborting startup — audio is optional.
    pub fn start() -> Self {
        let (send, receive) = mpsc::sync_channel(1);
        // Even asynchronous playback may block during audio-device changes.
        // Never initialize or touch Windows audio on the render/input threads.
        let spawned = thread::Builder::new()
            .name("Mouse Sidekick tap audio".into())
            .spawn(move || {
                let mut cache = std::collections::HashMap::new();
                while let Ok((index, volume)) = receive.recv() {
                    let wav = cache.entry((index, volume)).or_insert_with(|| {
                        crate::catalog::sound_bytes(index)
                            .and_then(|bytes| scaled_wav(&bytes, volume))
                            .unwrap_or_default()
                    });
                    if wav.is_empty() {
                        continue;
                    }
                    unsafe {
                        PlaySoundW(
                            wav.as_ptr().cast(),
                            std::ptr::null_mut(),
                            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
                        );
                    }
                }
                unsafe {
                    PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
                }
            });
        if let Err(error) = spawned {
            println!("Tap audio unavailable ({error}); continuing without sounds");
        }
        Self(send)
    }
    pub fn play(&self) {
        self.play_index(crate::SOUND_INDEX.load(std::sync::atomic::Ordering::Relaxed));
    }
    pub fn play_index(&self, index: usize) {
        use std::sync::atomic::Ordering;
        let _ = self
            .0
            .try_send((index, crate::VOLUME.load(Ordering::Relaxed)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sound_outputs_are_wellformed_for_playsound() {
        // PlaySoundW (SND_MEMORY) silently refuses malformed WAVs. Dump the
        // decoded parameters of every bundled sound so a bad entry (rate 0,
        // zero-length data, weird channel count) names itself. Also compares
        // source frames against the resampled output to expose lost packets.
        for (name, bytes) in crate::catalog::SOUNDS {
            let src = hound::WavReader::new(std::io::Cursor::new(bytes))
                .map(|r| {
                    let s = r.spec();
                    (
                        r.duration(),
                        s.sample_rate,
                        s.channels,
                        format!("{:?}", s.sample_format),
                    )
                })
                .map_err(|e| format!("{name}: src parse failed: {e}"));
            match scaled_wav(bytes, 30) {
                Err(e) => panic!("{name}: decode failed ({src:?}): {e}"),
                Ok(out) => {
                    let reader = hound::WavReader::new(std::io::Cursor::new(&out))
                        .unwrap_or_else(|e| panic!("{name}: wav parse failed: {e}"));
                    let spec = reader.spec();
                    let duration = reader.duration() as f32 / spec.sample_rate.max(1) as f32;
                    let src_info = src.unwrap();
                    println!(
                        "{name}: src frames={} rate={} ch={} fmt={} | out rate={} ch={} frames={} dur={:.2}s bytes={}",
                        src_info.0, src_info.1, src_info.2, src_info.3,
                        spec.sample_rate,
                        spec.channels,
                        reader.duration(),
                        duration,
                        out.len()
                    );
                    // Resampled frame count must match the source duration
                    // scaled by (out_rate/src_rate) — the symphonia RIFF
                    // reader silently dropped 50-98% of frames, so this
                    // ratio is the regression guard for the hound path.
                    let expected =
                        src_info.0 as f64 * (spec.sample_rate as f64 / src_info.1 as f64);
                    let ratio = reader.duration() as f64 / expected.max(1.0);
                    println!("{name}: frame ratio out/src_scaled = {ratio:.3}");
                    assert!(
                        ratio > 0.98,
                        "{name}: lost frames ({ratio:.3}) — wav decode must stay exact"
                    );
                }
            }
        }
    }

    #[test]
    fn all_sounds_decode_and_volume_is_reduced() {
        assert_eq!(crate::catalog::SOUNDS.len(), 15);
        for (name, bytes) in crate::catalog::SOUNDS {
            let reduced = scaled_wav(bytes, 30).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut reader = hound::WavReader::new(std::io::Cursor::new(reduced)).unwrap();
            let peak = reader
                .samples::<i16>()
                .map(|v| i32::from(v.unwrap()).abs())
                .max()
                .unwrap();
            assert!(peak > 0 && peak <= 9831, "{name}: {peak}");
        }
    }

    #[test]
    fn higher_bit_depth_and_surround_wavs_decode_and_downmix() {
        let spec = hound::WavSpec {
            channels: 3,
            sample_rate: 44_100,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
            for frame in 0..441 {
                let value = (frame % 97 - 48) * 60_000;
                for _ in 0..3 {
                    writer.write_sample(value).unwrap();
                }
            }
            writer.finalize().unwrap();
        }
        let decoded = decode(cursor.get_ref()).unwrap();
        assert_eq!(decoded.channels, 3);
        assert!((decoded.duration_seconds() - 0.01).abs() < 0.001);
        let mixed = scaled_wav(cursor.get_ref(), 50).unwrap();
        let reader = hound::WavReader::new(std::io::Cursor::new(mixed)).unwrap();
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().bits_per_sample, 16);
        assert_eq!(reader.duration(), 441);
    }
}
