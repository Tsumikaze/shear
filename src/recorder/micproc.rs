//! Microphone processing, applied before the mic is mixed (pure DSP, no
//! Windows calls, so it's unit-testable anywhere):
//! * **Mono**: one voice in both ears. Audio interfaces often put the mic on
//!   the left channel only; then the live channel is used on both sides
//!   instead of averaging it with silence (which would halve it).
//! * **Auto level**: raises a quiet voice towards a steady level (up to
//!   +20 dB) and tames a loud one, slowly, and never boosts background noise
//!   while you're not talking.
//! * The user's mic volume on top, then a soft limiter so boosts don't clip.

/// Samples per gain step (10 ms at 48 kHz).
const BLOCK: usize = 480;
/// Below this peak level the mic counts as quiet: the gain is held.
const GATE: f32 = 0.006; // about -44 dBFS
/// Where auto level puts the peaks of speech.
const TARGET: f32 = 0.35; // about -9 dBFS
const MAX_GAIN: f32 = 10.0; // +20 dB
const MIN_GAIN: f32 = 0.5; // -6 dB

pub struct MicProc {
    /// Slow per-channel loudness (mean square), to spot a dead channel.
    ms: [f32; 2],
    /// Current auto-level gain.
    gain: f32,
    /// Smoothed speech peak level.
    level: f32,
}

impl Default for MicProc {
    fn default() -> Self {
        Self { ms: [0.0; 2], gain: 1.0, level: TARGET }
    }
}

impl MicProc {
    /// Process 48 kHz stereo frames in place. `volume` is the user's mic
    /// volume (1.0 = 100 %).
    pub fn process(&mut self, frames: &mut [[f32; 2]], mono: bool, auto: bool, volume: f32) {
        for block in frames.chunks_mut(BLOCK) {
            self.process_block(block, mono, auto, volume);
        }
    }

    fn process_block(&mut self, block: &mut [[f32; 2]], mono: bool, auto: bool, volume: f32) {
        let n = block.len().max(1) as f32;
        // Per-channel loudness over ~1 s.
        let k = (n / 48_000.0).min(1.0);
        for c in 0..2 {
            let ms = block.iter().map(|f| f[c] * f[c]).sum::<f32>() / n;
            self.ms[c] += (ms - self.ms[c]) * k;
        }
        if mono {
            // A channel 20 dB quieter than the other is treated as unused.
            let (l, r) = (self.ms[0], self.ms[1]);
            let pick = if l > 100.0 * r { Some(0) } else if r > 100.0 * l { Some(1) } else { None };
            for f in block.iter_mut() {
                let m = match pick {
                    Some(c) => f[c],
                    None => (f[0] + f[1]) * 0.5,
                };
                *f = [m, m];
            }
        }

        let start_gain = self.gain;
        if auto {
            let peak = block.iter().map(|f| f[0].abs().max(f[1].abs())).fold(0.0, f32::max);
            if peak > GATE {
                // Follow speech peaks: up quickly, down slowly.
                let a = if peak > self.level { 0.3 } else { 0.02 };
                self.level += (peak - self.level) * a;
                let want = (TARGET / self.level.max(1e-4)).clamp(MIN_GAIN, MAX_GAIN);
                // Turn down fast (no blasts), turn up gently (~1.5 s).
                let a = if want < self.gain { 0.25 } else { 0.007 };
                self.gain += (want - self.gain) * a;
            }
        } else {
            self.gain = 1.0;
        }
        let end_gain = self.gain;

        // Ramp the gain across the block (no zipper noise), then limit.
        let len = block.len().max(1) as f32;
        for (i, f) in block.iter_mut().enumerate() {
            let g = (start_gain + (end_gain - start_gain) * (i as f32 + 1.0) / len) * volume;
            f[0] = soft_limit(f[0] * g);
            f[1] = soft_limit(f[1] * g);
        }
    }
}

/// Unchanged up to 0.8, then eases into 1.0 instead of clipping hard.
pub fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        let over = (a - KNEE) / (1.0 - KNEE);
        (KNEE + (1.0 - KNEE) * over.tanh()).copysign(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amp_l: f32, amp_r: f32, secs: f32) -> Vec<[f32; 2]> {
        (0..(48_000.0 * secs) as usize)
            .map(|i| {
                let s = (i as f32 * 2.0 * std::f32::consts::PI * 220.0 / 48_000.0).sin();
                [s * amp_l, s * amp_r]
            })
            .collect()
    }

    fn peak(f: &[[f32; 2]], c: usize) -> f32 {
        f.iter().map(|x| x[c].abs()).fold(0.0, f32::max)
    }

    #[test]
    fn mono_uses_the_live_channel() {
        let mut p = MicProc::default();
        let mut f = tone(0.2, 0.0, 2.0);
        p.process(&mut f, true, false, 1.0);
        let tail = &f[f.len() - 4800..];
        assert!((peak(tail, 0) - 0.2).abs() < 0.01, "left {}", peak(tail, 0));
        assert!((peak(tail, 1) - 0.2).abs() < 0.01, "right {}", peak(tail, 1));
    }

    #[test]
    fn stereo_is_left_alone() {
        let mut p = MicProc::default();
        let mut f = tone(0.2, 0.0, 1.0);
        p.process(&mut f, false, false, 1.0);
        assert!((peak(&f, 0) - 0.2).abs() < 0.01 && peak(&f, 1) == 0.0);
    }

    #[test]
    fn auto_level_raises_a_quiet_voice_but_not_silence() {
        let mut p = MicProc::default();
        let mut f = tone(0.03, 0.03, 6.0);
        p.process(&mut f, true, true, 1.0);
        let out = peak(&f[f.len() - 4800..], 0);
        assert!(out > 0.25 && out < 0.45, "quiet voice came out at {out}");
        // Silence afterwards stays silence-level (gain held, nothing to boost).
        let mut hiss = tone(0.002, 0.002, 2.0);
        p.process(&mut hiss, true, true, 1.0);
        assert!(peak(&hiss, 0) < 0.03, "hiss boosted to {}", peak(&hiss, 0));
    }

    #[test]
    fn loud_voice_is_turned_down_and_never_clips() {
        let mut p = MicProc::default();
        let mut f = tone(0.9, 0.9, 4.0);
        p.process(&mut f, true, true, 3.0);
        assert!(f.iter().all(|x| x[0].abs() <= 1.0 && x[1].abs() <= 1.0));
        assert_eq!(soft_limit(0.5), 0.5);
        assert!(soft_limit(5.0) <= 1.0 && soft_limit(-5.0) >= -1.0 && soft_limit(0.9) < 0.9);
    }
}
