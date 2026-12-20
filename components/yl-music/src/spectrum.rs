//! 频谱分析：对最近一窗样本做 FFT，按对数频率分桶成柱状图。
//!
//! 自研 1024 点迭代 FFT（基 2 蝶形），不引入第三方依赖；柱高用 dB 映射到
//! 0..1，并带峰值保持，掉柱速度由配置的 `spectrum_decay` 控制。
//!
//! 时间维度上做了两件事，都是为了让画面「像音乐」而不是「像噪声」：
//!
//! - 上升不是瞬时跳到新值，而是按固定时间常数逼近：单帧 FFT 的抖动不再
//!   直接变成柱高抖动，鼓点依然有力，但不会被一帧的毛刺带飞；
//! - 衰减按真实帧间隔换算：`decay` 的语义是「1/60 秒的保持系数」，帧率
//!   变成 30 或 120 时，落柱速度仍然一致。

/// FFT 点数，固定 1024：48kHz 下频率分辨率约 47Hz，足够画 48 根柱。
pub const FFT_SIZE: usize = 1024;

/// `decay` 的参考帧间隔：60fps。
const REF_DT: f32 = 1.0 / 60.0;
/// 上升时间常数（秒）：越小越跟手。
const RISE_SEC: f32 = 0.045;

pub struct Spectrum {
    bars: Vec<f32>,
    peaks: Vec<f32>,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    decay: f32,
}

impl Spectrum {
    pub fn new(bars: usize, decay: f32) -> Self {
        let bars = bars.clamp(8, 128);
        Self {
            bars: vec![0.0; bars],
            peaks: vec![0.0; bars],
            window: hann(FFT_SIZE),
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
            decay: decay.clamp(0.30, 0.98),
        }
    }

    pub fn bars(&self) -> &[f32] {
        &self.bars
    }

    pub fn peaks(&self) -> &[f32] {
        &self.peaks
    }

    /// 用最近 `FFT_SIZE` 个单声道样本更新柱高（按 60fps 的参考帧间隔）。
    pub fn update(&mut self, samples: &[f32], sample_rate: u32) {
        self.update_dt(samples, sample_rate, REF_DT);
    }

    /// 用真实帧间隔更新柱高。
    pub fn update_dt(&mut self, samples: &[f32], sample_rate: u32, dt: f32) {
        if samples.is_empty() {
            self.idle_dt(dt);
            return;
        }
        let n = FFT_SIZE;
        let take = samples.len().min(n);
        let pad = n - take;
        for v in self.re.iter_mut() {
            *v = 0.0;
        }
        for v in self.im.iter_mut() {
            *v = 0.0;
        }
        let start = samples.len() - take;
        for i in 0..take {
            self.re[pad + i] = samples[start + i] * self.window[pad + i];
        }
        fft(&mut self.re, &mut self.im);

        let rate = sample_rate.max(1) as f32;
        let bin_hz = rate / n as f32;
        let min_hz = 40.0_f32.max(bin_hz);
        let max_hz = (rate * 0.5).min(16_000.0);
        let ratio = max_hz / min_hz;
        let bars = self.bars.len();
        let frames = (dt.max(0.0) / REF_DT).clamp(0.0, 8.0);
        let keep = self.decay.powf(frames);
        let rise = 1.0 - (-dt.max(0.0) / RISE_SEC).exp();

        for b in 0..bars {
            let lo = min_hz * ratio.powf(b as f32 / bars as f32);
            let hi = min_hz * ratio.powf((b + 1) as f32 / bars as f32);
            let i0 = ((lo / bin_hz) as usize).clamp(1, n / 2 - 1);
            let i1 = ((hi / bin_hz) as usize).clamp(i0 + 1, n / 2);
            let mut mag = 0.0_f32;
            for i in i0..i1 {
                let m =
                    (self.re[i] * self.re[i] + self.im[i] * self.im[i]).sqrt();
                if m > mag {
                    mag = m;
                }
            }
            let level = db_level(mag);
            let prev = self.bars[b];
            // 上升按时间常数逼近、下降按 decay 保持：鼓点照样顶起来，
            // 但单帧的毛刺不会再让柱子一帧一个样地乱跳。
            self.bars[b] = if level > prev {
                prev + (level - prev) * rise
            } else {
                (prev * keep).max(level)
            };
            let peak = self.peaks[b];
            self.peaks[b] = if self.bars[b] > peak {
                self.bars[b]
            } else {
                (peak * keep).max(self.bars[b])
            };
        }
    }

    /// 暂停/停止时让柱子自然落下（按 60fps 的参考帧间隔）。
    pub fn idle(&mut self) {
        self.idle_dt(REF_DT);
    }

    /// 按真实帧间隔让柱子落下。
    pub fn idle_dt(&mut self, dt: f32) {
        let keep = self.decay.powf((dt.max(0.0) / REF_DT).clamp(0.0, 8.0));
        for i in 0..self.bars.len() {
            self.bars[i] *= keep;
            self.peaks[i] = (self.peaks[i] * keep).max(self.bars[i]);
        }
    }

    pub fn reset(&mut self) {
        self.bars.iter_mut().for_each(|v| *v = 0.0);
        self.peaks.iter_mut().for_each(|v| *v = 0.0);
    }

    /// 柱子是否全部归零，用于判定可以停帧。
    pub fn is_silent(&self) -> bool {
        self.bars.iter().all(|v| *v < 0.01)
            && self.peaks.iter().all(|v| *v < 0.01)
    }
}

fn hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let phase = std::f64::consts::TAU * i as f64 / n as f64;
            0.5 - 0.5 * phase.cos() as f32
        })
        .collect()
}

/// 幅度转 0..1：-60dB 以下算 0，0dB 算 1。
fn db_level(mag: f32) -> f32 {
    if mag <= 1e-6 {
        return 0.0;
    }
    let db = 20.0 * mag.log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// 原地基 2 迭代 FFT：`re`/`im` 长度必须是 2 的幂。
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    if n <= 1 || im.len() != n {
        return;
    }

    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2;
    while len <= n {
        let ang = -std::f64::consts::TAU / len as f64;
        let half = len / 2;
        for i in (0..n).step_by(len) {
            for k in 0..half {
                let phase = ang * k as f64;
                let (wr, wi) = (phase.cos() as f32, phase.sin() as f32);
                let a = i + k;
                let b = a + half;
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, rate: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                (std::f64::consts::TAU * freq as f64 * i as f64 / rate as f64)
                    .sin() as f32
            })
            .collect()
    }

    fn loudest_bar(spectrum: &Spectrum) -> usize {
        spectrum
            .bars()
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    #[test]
    fn detects_a_pure_tone() {
        let mut spectrum = Spectrum::new(32, 0.5);
        let samples = sine(1000.0, 48_000.0, FFT_SIZE);
        // 上升是按时间常数逼近的：单帧只走一小段，多帧之后才落到满格。
        spectrum.update(&samples, 48_000);
        assert!(
            spectrum.bars()[loudest_bar(&spectrum)] < 0.6,
            "单帧不该直接跳到满格"
        );
        for _ in 0..12 {
            spectrum.update(&samples, 48_000);
        }
        let loud = loudest_bar(&spectrum);
        assert!(
            (15..=19).contains(&loud),
            "1kHz 在对数分桶里应落在中部，实际 {loud}"
        );
        assert!(spectrum.bars()[loud] > 0.6);
    }

    #[test]
    fn silent_input_stays_flat() {
        let mut spectrum = Spectrum::new(16, 0.6);
        spectrum.update(&vec![0.0; FFT_SIZE], 48_000);
        assert!(spectrum.is_silent());
        assert!(spectrum.bars().iter().all(|v| *v == 0.0));
    }

    #[test]
    fn bar_count_is_clamped() {
        let spectrum = Spectrum::new(3, 0.9);
        assert_eq!(spectrum.bars().len(), 8);
        let spectrum = Spectrum::new(500, 0.9);
        assert_eq!(spectrum.bars().len(), 128);
    }

    #[test]
    fn peaks_hold_then_decay() {
        let mut spectrum = Spectrum::new(16, 0.5);
        spectrum.update(&sine(1000.0, 48_000.0, FFT_SIZE), 48_000);
        let loud = loudest_bar(&spectrum);
        let peak_before = spectrum.peaks()[loud];
        spectrum.idle();
        let peak_after = spectrum.peaks()[loud];
        assert!(peak_after < peak_before, "峰值应缓慢回落");
        assert!(peak_after > 0.0);
    }

    #[test]
    fn reset_clears_everything() {
        let mut spectrum = Spectrum::new(16, 0.5);
        spectrum.update(&sine(500.0, 48_000.0, FFT_SIZE), 48_000);
        spectrum.reset();
        assert!(spectrum.is_silent());
    }

    #[test]
    fn empty_input_just_decays() {
        let mut spectrum = Spectrum::new(16, 0.5);
        spectrum.update(&sine(500.0, 48_000.0, FFT_SIZE), 48_000);
        spectrum.update(&[], 48_000);
        assert!(spectrum.bars().iter().all(|v| *v < 0.6));
    }
}
