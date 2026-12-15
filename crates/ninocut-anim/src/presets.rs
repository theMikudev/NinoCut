//! Reusable motion-graphics presets built from native animation channels.
//!
//! Presets return ordinary [`AnimationClip`] values with linear or cubic
//! keyframes; nothing here is a renderer special case.

use ninocut_core::{Time, Vec3};

use crate::{AnimationChannel, AnimationClip, AnimValue, ClipId, Easing, Keyframe, PropertyPath};

fn ease_out() -> Easing {
    Easing::cubic_bezier(0.2, 0.0, 0.0, 1.0).unwrap_or(Easing::Linear)
}

fn clip(id: ClipId, name: &str, start: Time, duration: Time) -> Result<AnimationClip, crate::AnimError> {
    let mut clip = AnimationClip::new(id, name, duration)?;
    clip.start = start;
    Ok(clip)
}

/// Fade a node from transparent to fully opaque.
pub fn fade_in(
    id: ClipId,
    start: Time,
    duration: Time,
) -> Result<AnimationClip, crate::AnimError> {
    let mut clip = clip(id, "Fade In", start, duration)?;
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::with_easing(Time::ZERO, AnimValue::scalar(0.0), ease_out()),
                Keyframe::new(duration, AnimValue::scalar(1.0)),
            ],
        )?,
    )?;
    Ok(clip)
}

/// Fade a node from fully opaque to transparent.
pub fn fade_out(
    id: ClipId,
    start: Time,
    duration: Time,
) -> Result<AnimationClip, crate::AnimError> {
    let mut clip = clip(id, "Fade Out", start, duration)?;
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::with_easing(Time::ZERO, AnimValue::scalar(1.0), ease_out()),
                Keyframe::new(duration, AnimValue::scalar(0.0)),
            ],
        )?,
    )?;
    Ok(clip)
}

/// Slide a node from `from` to `to` while fading it in.
pub fn slide_in(
    id: ClipId,
    start: Time,
    duration: Time,
    from: Vec3,
    to: Vec3,
) -> Result<AnimationClip, crate::AnimError> {
    let mut clip = clip(id, "Slide In", start, duration)?;
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Position,
            vec![
                Keyframe::with_easing(Time::ZERO, AnimValue::vec3(from), ease_out()),
                Keyframe::new(duration, AnimValue::vec3(to)),
            ],
        )?,
    )?;
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::with_easing(Time::ZERO, AnimValue::scalar(0.0), ease_out()),
                Keyframe::new(duration, AnimValue::scalar(1.0)),
            ],
        )?,
    )?;
    Ok(clip)
}

/// Scale a node up from `scale` to 1.0 while fading it in.
pub fn pop_in(
    id: ClipId,
    start: Time,
    duration: Time,
    scale: f32,
) -> Result<AnimationClip, crate::AnimError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(crate::AnimError::NonFiniteValue {
            path: PropertyPath::Scale,
        });
    }
    let mut clip = clip(id, "Pop In", start, duration)?;
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Scale,
            vec![
                Keyframe::with_easing(
                    Time::ZERO,
                    AnimValue::vec3(Vec3::new(scale, scale, 1.0)),
                    ease_out(),
                ),
                Keyframe::new(duration, AnimValue::vec3(Vec3::new(1.0, 1.0, 1.0))),
            ],
        )?,
    )?;
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::with_easing(Time::ZERO, AnimValue::scalar(0.0), ease_out()),
                Keyframe::new(duration, AnimValue::scalar(1.0)),
            ],
        )?,
    )?;
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use ninocut_core::{FrameRate, Time, Vec3};

    use super::{fade_in, pop_in, slide_in};
    use crate::{AnimValue, ClipId, PropertyPath};

    fn scalar(sample: &crate::AnimationSample, path: PropertyPath) -> f32 {
        match sample.get(&path).expect("sample has the channel") {
            AnimValue::Scalar { value } => *value,
            other => panic!("expected scalar, got {other:?}"),
        }
    }

    fn vector(sample: &crate::AnimationSample, path: PropertyPath) -> Vec3 {
        match sample.get(&path).expect("sample has the channel") {
            AnimValue::Vec3 { value } => *value,
            other => panic!("expected vec3, got {other:?}"),
        }
    }

    #[test]
    fn fade_in_reaches_half_opacity_near_the_middle() {
        let clip = fade_in(
            ClipId::new("fade").unwrap(),
            Time::ZERO,
            Time::new(1, 1).unwrap(),
        )
        .unwrap();
        let sample = clip
            .evaluate_at_time(Time::new(1, 2).unwrap())
            .unwrap()
            .unwrap();
        let opacity = scalar(&sample, PropertyPath::Opacity);
        assert!(opacity > 0.5 && opacity < 1.0, "opacity {opacity}");
    }

    #[test]
    fn slide_in_starts_at_the_source_and_reaches_the_target() {
        let clip = slide_in(
            ClipId::new("slide").unwrap(),
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            Vec3::new(-100.0, 0.0, 0.0),
            Vec3::ZERO,
        )
        .unwrap();
        let start = clip.evaluate_at_time(Time::ZERO).unwrap().unwrap();
        assert_eq!(
            vector(&start, PropertyPath::Position),
            Vec3::new(-100.0, 0.0, 0.0)
        );
        let end = clip
            .evaluate_at_time(Time::new(1, 1).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(vector(&end, PropertyPath::Position), Vec3::ZERO);
    }

    #[test]
    fn pop_in_scales_up_and_rejects_invalid_scales() {
        let clip = pop_in(
            ClipId::new("pop").unwrap(),
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            0.5,
        )
        .unwrap();
        let start = clip
            .evaluate_at_frame(0, FrameRate::new(30, 1).unwrap())
            .unwrap()
            .unwrap();
        let scale = vector(&start, PropertyPath::Scale);
        assert!((scale.x - 0.5).abs() < f32::EPSILON);
        assert!(pop_in(
            ClipId::new("bad").unwrap(),
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            0.0
        )
        .is_err());
    }
}