//! Mic, headphones and volume rules, the same as Discord's.
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Voice {
    pub mute: bool,
    pub deaf: bool,
}

/// Tapping the mic. While deafened, asking to unmute turns both back on.
pub fn tap_mic(v: Voice) -> Value {
    json!({ "mute": !(v.mute || v.deaf) })
}

/// Tapping the headphones. `mute` is never sent: Discord remembers how the
/// mic was and restores it when audio comes back.
pub fn tap_deaf(v: Voice) -> Value {
    json!({ "deaf": !v.deaf })
}

/// The pipe uses amplitude, and Discord's screen a perceived percentage.
/// Same curve as the Discord client (checked in December 2026).
pub fn to_percent(amplitude: f64) -> f64 {
    if amplitude <= 0.0 {
        return 0.0;
    }
    let a = amplitude / 100.0;
    let p = if a < 1.0 {
        a.powf(1.0 / 2.8)
    } else {
        20.0 * a.log10() / 6.0 + 1.0
    };
    (p * 100.0).clamp(0.0, 200.0)
}

pub fn to_amplitude(percent: f64) -> f64 {
    let p = percent.clamp(0.0, 200.0) / 100.0;
    let a = if p < 1.0 {
        p.powf(2.8)
    } else {
        10f64.powf((p - 1.0) * 6.0 / 20.0)
    };
    (a * 100.0).min(200.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mimics Discord: the stored mic state is independent of the headphones,
    /// and from the outside "mute" is true if either one is.
    #[derive(Default)]
    struct FakeDiscord {
        mute: bool,
        deaf: bool,
    }
    impl FakeDiscord {
        fn seen(&self) -> Voice {
            Voice {
                mute: self.mute || self.deaf,
                deaf: self.deaf,
            }
        }
        fn set(&mut self, v: Value) {
            if let Some(d) = v["deaf"].as_bool() {
                self.deaf = d;
            }
            if let Some(m) = v["mute"].as_bool() {
                if m != self.seen().mute {
                    self.mute = !self.deaf && !self.mute;
                    if !self.mute {
                        self.deaf = false;
                    }
                }
            }
        }
        fn mic(&mut self) {
            self.set(tap_mic(self.seen()))
        }
        fn deafen(&mut self) {
            self.set(tap_deaf(self.seen()))
        }
    }

    #[test]
    fn a_muted_mic_stays_muted_when_audio_returns() {
        let mut d = FakeDiscord::default();
        d.mic();
        d.deafen();
        d.deafen();
        assert_eq!(
            d.seen(),
            Voice {
                mute: true,
                deaf: false
            }
        );
    }

    #[test]
    fn an_open_mic_comes_back_open() {
        let mut d = FakeDiscord::default();
        d.deafen();
        assert_eq!(
            d.seen(),
            Voice {
                mute: true,
                deaf: true
            }
        );
        d.deafen();
        assert_eq!(d.seen(), Voice::default());
    }

    #[test]
    fn tapping_the_mic_while_deafened_restores_everything() {
        for muted in [false, true] {
            let mut d = FakeDiscord {
                mute: muted,
                deaf: true,
            };
            d.mic();
            assert_eq!(d.seen(), Voice::default());
        }
    }

    #[test]
    fn volume_uses_discords_curve() {
        assert!((to_amplitude(50.0) - 14.36).abs() < 0.01);
        assert!((to_amplitude(200.0) - 199.53).abs() < 0.01);
    }

    #[test]
    fn volume_round_trips() {
        for p in [0.0, 1.0, 50.0, 100.0, 145.0, 200.0] {
            assert!((to_percent(to_amplitude(p)) - p).abs() < 0.5, "{p}");
        }
    }
}
