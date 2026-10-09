use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// TRS transform. Units are metres, Y-up (glTF convention).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub translation: Vec3,
    #[serde(with = "quat_serde")]
    pub rotation: Quat,
    pub scale: Vec3,
}

mod quat_serde {
    use glam::Quat;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Repr([f32; 4]);

    pub fn serialize<S: Serializer>(q: &Quat, s: S) -> Result<S::Ok, S::Error> {
        Repr(q.to_array()).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Quat, D::Error> {
        let Repr(a) = Repr::deserialize(d)?;
        Ok(Quat::from_array(a))
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// Position only.
    pub fn at(translation: Vec3) -> Self {
        Transform { translation, ..Self::IDENTITY }
    }

    /// Local-to-parent matrix in column-major, glTF order.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_translation(self.translation) * Mat4::from_quat(self.rotation)
            * Mat4::from_scale(self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_identity() {
        assert_eq!(Transform::IDENTITY.matrix(), Mat4::IDENTITY);
    }

    #[test]
    fn translation_applies() {
        let t = Transform::at(Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(t.matrix() * Vec3::ZERO.extend(1.0), Vec3::new(1.0, 2.0, 3.0).extend(1.0));
    }

    #[test]
    fn round_trips_through_serde() {
        let t = Transform {
            translation: Vec3::new(0.1, 0.2, 0.3),
            rotation: Quat::from_rotation_y(1.23),
            scale: Vec3::new(2.0, 1.0, 0.5),
        };
        let json = serde_json::to_string(&t).unwrap();
        let back: Transform = serde_json::from_str(&json).unwrap();
        assert_eq!(t, back);
    }
}
