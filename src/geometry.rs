#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub grip_x: f32,
    pub grip_y: f32,
    pub angle: f32,
    pub rod_len: f32,
    pub hand_len: f32,
    pub width: f32,
    pub press: f32,
}

// Same reach / fingertip correction as TinyHand ArmView. Coordinates here are
// Windows physical pixels (Y down), rather than AppKit points (Y up).
pub fn aim(cursor: (f32, f32), h: f32, grip_x: f32, press: f32, asset: HandGeometry) -> Pose {
    let (x, y) = cursor;
    let HandGeometry {
        aspect,
        hand_fraction,
        tip_fraction,
        tip_x,
        rod_x,
    } = asset;
    let grip_y = h * 1.12;
    let dx = x - grip_x;
    let dy = grip_y - y;
    let reach = dx.hypot(dy);
    let hand_len = crate::POINTER_SIZE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0
        * h
        * (1.0 - 0.06 * press);
    let scale = hand_len / hand_fraction;
    let width = scale * aspect;
    let hand_tip = tip_fraction * scale;
    let tip_offset = (tip_x - rod_x) * width;
    let along = (reach * reach - tip_offset * tip_offset).max(0.0).sqrt();
    let rod_len = (along - hand_tip).max(h * 0.05);
    let rotation = dy.atan2(dx) - (rod_len + hand_tip).atan2(tip_offset);
    Pose {
        grip_x,
        grip_y,
        angle: rotation,
        rod_len,
        hand_len,
        width,
        press,
    }
}

#[derive(Clone, Copy)]
pub struct HandGeometry {
    pub aspect: f32,
    pub hand_fraction: f32,
    pub tip_fraction: f32,
    pub tip_x: f32,
    pub rod_x: f32,
}

pub fn transform_point(p: Pose, x: f32, y: f32) -> (f32, f32) {
    let (s, c) = p.angle.sin_cos();
    (p.grip_x + c * x - s * y, p.grip_y - s * x - c * y)
}

/// Damped angular spring for the custom-pointer "wobble" mode. The body
/// hangs off the rod attachment point; pointer motion tilts it against the
/// movement direction, and stopping lets it swing back and settle after a
/// few visible oscillations, like a jointed physical object.
#[derive(Default)]
pub struct Wobble {
    angle: f32,
    velocity: f32,
    velocity_x: f32,
    velocity_y: f32,
}

const LAG: f32 = 0.055;
const MAX_TILT: f32 = 0.6;
const FREQUENCY: f32 = 1.6;
const DAMPING: f32 = 0.16;

impl Wobble {
    /// Advance the spring by `dt` seconds. `delta` is the pivot displacement
    /// since the previous frame in screen pixels; `arm` is the
    /// pivot→bob direction in screen space; `amplitude` scales the swing
    /// (1.0 = natural tilt). Returns the wobble angle in radians to add on
    /// top of the base rotation.
    pub fn step(&mut self, dt: f32, delta: (f32, f32), arm: (f32, f32), amplitude: f32) -> f32 {
        let dt = dt.clamp(0.001, 0.1);
        let instant = (delta.0 / dt, delta.1 / dt);
        let blend = 1.0 - (-dt / 0.05).exp();
        self.velocity_x += (instant.0 - self.velocity_x) * blend;
        self.velocity_y += (instant.1 - self.velocity_y) * blend;
        let length_squared = arm.0 * arm.0 + arm.1 * arm.1;
        // Small-angle pendulum: the bob (hotspot side) trails the pivot.
        let drive = if length_squared < 1.0 {
            0.0
        } else {
            let limit = (MAX_TILT * amplitude.clamp(0.0, 3.0)).max(0.0);
            (-(LAG
                * (self.velocity_x * -arm.1 + self.velocity_y * arm.0))
                / length_squared)
                .clamp(-limit, limit)
        };
        let omega = std::f32::consts::TAU * FREQUENCY;
        // Semi-implicit Euler keeps the spring stable at the 16 ms cadence.
        self.velocity += (omega * omega * (drive - self.angle)
            - 2.0 * DAMPING * omega * self.velocity)
            * dt;
        self.angle += self.velocity * dt;
        if self.angle.abs() < 0.0008
            && self.velocity.abs() < 0.008
            && drive.abs() < 0.0008
        {
            self.angle = 0.0;
            self.velocity = 0.0;
        }
        self.angle
    }

    /// True while the spring still needs frames to settle.
    pub fn active(&self) -> bool {
        self.angle != 0.0 || self.velocity != 0.0
    }

    pub fn reset(&mut self) {
        self.angle = 0.0;
        self.velocity = 0.0;
        self.velocity_x = 0.0;
        self.velocity_y = 0.0;
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> HandGeometry {
        HandGeometry {
            aspect: 0.4,
            hand_fraction: 0.3,
            tip_fraction: 0.29,
            tip_x: 0.47,
            rod_x: 0.50,
        }
    }

    #[test]
    fn fingertip_hits_target() {
        for (x, y) in [(100.0, 80.0), (960.0, 540.0), (1800.0, 900.0)] {
            let p = aim((x, y), 1080.0, 1200.0, 0.0, asset());
            let fingertip_x = (0.47 - 0.50) * p.width;
            let fingertip_y = p.rod_len + p.hand_len * 0.29 / 0.3;
            let (tx, ty) = transform_point(p, fingertip_x, fingertip_y);
            assert!((tx - x).abs() < 0.01, "x: {tx} vs {x}");
            assert!((ty - y).abs() < 0.01, "y: {ty} vs {y}");
        }
    }

    #[test]
    fn pressed_pose_stays_finite() {
        let p = aim((0.0, 1080.0), 1080.0, 288.0, 1.0, asset());
        assert!(p.angle.is_finite() && p.rod_len > 0.0 && p.hand_len > 0.0);
    }

    #[test]
    fn wobble_tilts_against_motion_and_settles() {
        let mut wobble = Wobble::default();
        let arm = (0.0, -100.0);
        // Constant rightward motion at 1000 px/s for ~0.3 s.
        for _ in 0..19 {
            wobble.step(1.0 / 60.0, (1000.0 / 60.0, 0.0), arm, 1.0);
        }
        assert!(
            wobble.angle < -0.05,
            "body should lag motion: {}",
            wobble.angle
        );
        // Motion stops: the body swings past zero a few times, then rests.
        let mut crossings = 0;
        let mut last = wobble.angle.signum();
        for _ in 0..330 {
            let angle = wobble.step(1.0 / 60.0, (0.0, 0.0), arm, 1.0);
            let sign = angle.signum();
            if sign != last && angle.abs() > 0.001 && last != 0.0 {
                crossings += 1;
            }
            if angle != 0.0 {
                last = sign;
            }
        }
        assert!(crossings >= 2, "should oscillate: {crossings}");
        assert_eq!(wobble.angle, 0.0);
        assert!(!wobble.active());
    }

    #[test]
    fn wobble_drive_follows_arm_orientation() {
        let mut upright = Wobble::default();
        let mut flipped = Wobble::default();
        for _ in 0..10 {
            upright.step(1.0 / 60.0, (600.0 / 60.0, 0.0), (0.0, -100.0), 1.0);
            flipped.step(1.0 / 60.0, (600.0 / 60.0, 0.0), (0.0, 100.0), 1.0);
        }
        // Hotspot below the anchor wobbles with the mirrored sign.
        assert!(upright.angle * flipped.angle < 0.0);
        assert!((upright.angle + flipped.angle).abs() < 0.01);
    }
}
