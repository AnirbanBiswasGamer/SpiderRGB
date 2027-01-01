use crate::engine::EffectType;
use crate::util::RgbColor;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::GUID;

const FFT_SIZE: usize = 1024;
const BAND_COUNT: usize = 15;
const IEEE_FLOAT_GUID: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

#[derive(Debug, Clone)]
pub struct AudioFrameSnapshot {
    #[allow(dead_code)]
    pub is_capturing: bool,
    pub level: f32,
    pub bass: f32,
    #[allow(dead_code)]
    pub mid: f32,
    pub treble: f32,
    pub bands15: [f32; BAND_COUNT],
}

impl Default for AudioFrameSnapshot {
    fn default() -> Self {
        Self::silent()
    }
}

impl AudioFrameSnapshot {
    pub const fn silent() -> Self {
        Self {
            is_capturing: false,
            level: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            bands15: [0.0; BAND_COUNT],
        }
    }
}

struct DspState {
    ring: [f32; FFT_SIZE],
    ring_pos: usize,
    hann: [f64; FFT_SIZE],
    re: [f64; FFT_SIZE],
    im: [f64; FFT_SIZE],
    smoothed_bands: [f32; BAND_COUNT],
    smoothed_level: f32,
    smoothed_bass: f32,
    smoothed_mid: f32,
    smoothed_treble: f32,
    agc_peak: f32,
    latest: AudioFrameSnapshot,
}

impl DspState {
    fn new() -> Self {
        let mut hann = [0.0f64; FFT_SIZE];
        for (i, w) in hann.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * i as f64 / (FFT_SIZE - 1) as f64).cos());
        }
        Self {
            ring: [0.0; FFT_SIZE],
            ring_pos: 0,
            hann,
            re: [0.0; FFT_SIZE],
            im: [0.0; FFT_SIZE],
            smoothed_bands: [0.0; BAND_COUNT],
            smoothed_level: 0.0,
            smoothed_bass: 0.0,
            smoothed_mid: 0.0,
            smoothed_treble: 0.0,
            agc_peak: 0.08,
            latest: AudioFrameSnapshot::silent(),
        }
    }

    fn process_mono(&mut self, samples: &[f32], sample_rate: i32) -> AudioFrameSnapshot {
        if samples.is_empty() {
            return self.latest.clone();
        }

        let mut sum_sq = 0.0f64;
        for &s in samples {
            let sf = s as f64;
            sum_sq += sf * sf;
            self.ring[self.ring_pos] = s;
            self.ring_pos = (self.ring_pos + 1) % FFT_SIZE;
        }

        let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
        if rms > self.agc_peak {
            self.agc_peak = self.agc_peak * 0.75 + rms * 0.25;
        } else {
            self.agc_peak = (self.agc_peak * 0.996).max(0.035);
        }

        let norm_level = (rms / (self.agc_peak * 1.15)).clamp(0.0, 1.0);

        for i in 0..FFT_SIZE {
            let s = self.ring[(self.ring_pos + i) % FFT_SIZE] as f64;
            self.re[i] = s * self.hann[i];
            self.im[i] = 0.0;
        }
        fft_in_place(&mut self.re, &mut self.im);

        let usable_rate = sample_rate.clamp(16000, 192000) as f64;
        let bin_hz = usable_rate / FFT_SIZE as f64;
        let f_min = 35.0f64;
        let f_max = 12000.0f64;
        let ratio = f_max / f_min;
        let scale_ref = (self.agc_peak.max(0.035) as f64) * (FFT_SIZE as f64 * 0.18);

        for b in 0..BAND_COUNT {
            let lo_hz = f_min * ratio.powf(b as f64 / BAND_COUNT as f64);
            let hi_hz = f_min * ratio.powf((b + 1) as f64 / BAND_COUNT as f64);
            let lo_bin = ((lo_hz / bin_hz).floor() as isize).clamp(1, (FFT_SIZE / 2 - 1) as isize) as usize;
            let hi_bin = ((hi_hz / bin_hz).ceil() as isize).clamp(lo_bin as isize, (FFT_SIZE / 2 - 1) as isize) as usize;

            let mut peak_mag = 0.0f64;
            for k in lo_bin..=hi_bin {
                let mag = self.re[k].hypot(self.im[k]);
                if mag > peak_mag {
                    peak_mag = mag;
                }
            }
            let tilt = 1.0 + (b as f64 / (BAND_COUNT - 1) as f64) * 1.4;
            let val = ((peak_mag * tilt) / scale_ref).clamp(0.0, 1.0) as f32;
            self.smoothed_bands[b] = if val >= self.smoothed_bands[b] {
                self.smoothed_bands[b] * 0.35 + val * 0.65
            } else {
                self.smoothed_bands[b] * 0.80 + val * 0.20
            };
        }

        let bass = agg_range(&self.smoothed_bands, 0, 2);
        let mid = agg_range(&self.smoothed_bands, 3, 9);
        let treble = agg_range(&self.smoothed_bands, 10, 14);

        self.smoothed_level = if norm_level >= self.smoothed_level {
            self.smoothed_level * 0.30 + norm_level * 0.70
        } else {
            self.smoothed_level * 0.82 + norm_level * 0.18
        };
        self.smoothed_bass = bass;
        self.smoothed_mid = mid;
        self.smoothed_treble = treble;

        let snap = AudioFrameSnapshot {
            is_capturing: true,
            level: self.smoothed_level,
            bass: self.smoothed_bass,
            mid: self.smoothed_mid,
            treble: self.smoothed_treble,
            bands15: self.smoothed_bands,
        };
        self.latest = snap.clone();
        snap
    }
}

fn agg_range(bands: &[f32; BAND_COUNT], start: usize, end: usize) -> f32 {
    let mut sum = 0.0f32;
    let mut max = 0.0f32;
    let count = (end - start + 1) as f32;
    for &v in &bands[start..=end] {
        sum += v;
        if v > max {
            max = v;
        }
    }
    let avg = if count > 0.0 { sum / count } else { 0.0 };
    (0.65 * max + 0.35 * avg).clamp(0.0, 1.0)
}

fn fft_in_place(re: &mut [f64; FFT_SIZE], im: &mut [f64; FFT_SIZE]) {
    let n = FFT_SIZE;
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * PI / len as f64;
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();
        let half = len >> 1;

        let mut i = 0usize;
        while i < n {
            let mut wr = 1.0f64;
            let mut wi = 0.0f64;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let x_re = re[i + k + half];
                let x_im = im[i + k + half];
                let v_re = x_re * wr - x_im * wi;
                let v_im = x_re * wi + x_im * wr;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let next_wr = wr * wlen_re - wi * wlen_im;
                wi = wr * wlen_im + wi * wlen_re;
                wr = next_wr;
            }
            i += len;
        }
        len <<= 1;
    }
}

pub fn render_music_frame(
    mode: EffectType,
    out: &mut [RgbColor],
    primary: RgbColor,
    secondary: RgbColor,
    reverse: bool,
    audio: &AudioFrameSnapshot,
    brightness: f64,
) {
    let led_count = out.len();
    if led_count == 0 {
        return;
    }
    let bright = brightness.clamp(0.0, 1.0);

    match mode {
        EffectType::MusicBassPulse => {
            let punch = (audio.bass as f64 * 1.18).clamp(0.0, 1.0).powf(1.35);
            let base_glow = primary.scale(0.07);
            let peak = primary.lerp(secondary, punch);
            let col = base_glow
                .lerp(peak, punch.max(audio.level as f64 * 0.35))
                .scale(bright);
            out.fill(col);
        }
        EffectType::MusicMeter => {
            if led_count == 1 {
                out[0] = primary
                    .lerp(secondary, audio.level as f64)
                    .scale((audio.level as f64).max(0.06) * bright);
                return;
            }
            let filled = (audio.level as f64 * 1.1).clamp(0.0, 1.0) * led_count as f64;
            let track = primary.scale(0.04 * bright);
            for i in 0..led_count {
                let t = i as f64 / (led_count - 1) as f64;
                let cov = (filled - i as f64).clamp(0.0, 1.0);
                let col = primary.lerp(secondary, t);
                let idx = if reverse { i } else { led_count - 1 - i };
                out[idx] = if cov <= 0.0 {
                    track
                } else {
                    track.lerp(col.scale(bright), cov)
                };
            }
        }
        _ => {
            // MusicSpectrum
            if led_count == 1 {
                let energy = (audio.bass as f64 * 0.55
                    + audio.mid as f64 * 0.30
                    + audio.treble as f64 * 0.25)
                    .clamp(0.04, 1.0);
                out[0] = primary
                    .lerp(secondary, audio.treble as f64)
                    .scale(energy * bright);
                return;
            }
            for i in 0..led_count {
                let u = i as f64 / (led_count - 1) as f64;
                let band_idx = ((u * (BAND_COUNT - 1) as f64).round() as usize).min(BAND_COUNT - 1);
                let mag = audio.bands15[band_idx] as f64;
                let intensity = mag.powf(1.1).max(0.05);
                let col = primary.lerp(secondary, u);
                let idx = if reverse { i } else { led_count - 1 - i };
                out[idx] = col.scale(intensity * bright);
            }
        }
    }
}

pub struct AudioVisualizer {
    dsp: Arc<Mutex<DspState>>,
    stop_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Default for AudioVisualizer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioVisualizer {
    pub fn new() -> Self {
        Self {
            dsp: Arc::new(Mutex::new(DspState::new())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    pub fn current(&self) -> AudioFrameSnapshot {
        self.dsp
            .lock()
            .map(|d| d.latest.clone())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn process_mono_samples(&self, samples: &[f32], sample_rate: i32) -> AudioFrameSnapshot {
        self.dsp
            .lock()
            .map(|mut d| d.process_mono(samples, sample_rate))
            .unwrap_or_default()
    }

    pub fn ensure_started(&mut self) {
        if self.thread.is_some() {
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        let dsp = Arc::clone(&self.dsp);
        let stop = Arc::clone(&self.stop_flag);
        self.thread = Some(
            thread::Builder::new()
                .name("SpiderRGB.Wasapi".into())
                .spawn(move || capture_loop(dsp, stop))
                .expect("failed to spawn audio thread"),
        );
    }

    pub fn stop(&mut self) {
        if self.thread.is_none() {
            return;
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        if let Ok(mut d) = self.dsp.lock() {
            d.latest = AudioFrameSnapshot::silent();
        }
    }
}

impl Drop for AudioVisualizer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy)]
struct WaveFormatInfo {
    channels: usize,
    sample_rate: i32,
    bits: usize,
    block_align: usize,
    is_float: bool,
}

unsafe fn parse_wave_format(fmt: *const WAVEFORMATEX) -> WaveFormatInfo {
    let wf = unsafe { &*fmt };
    let tag = wf.wFormatTag;
    let channels = (wf.nChannels as usize).max(1);
    let sample_rate = if wf.nSamplesPerSec > 0 {
        wf.nSamplesPerSec as i32
    } else {
        48000
    };
    let bits = if wf.wBitsPerSample > 0 {
        wf.wBitsPerSample as usize
    } else {
        32
    };
    let block_align = if wf.nBlockAlign > 0 {
        wf.nBlockAlign as usize
    } else {
        channels * 4
    };
    let mut is_float = tag == 3;
    if tag == 0xFFFE {
        let ptr = fmt as *const u8;
        let mut guid_bytes = [0u8; 16];
        unsafe {
            std::ptr::copy_nonoverlapping(ptr.add(24), guid_bytes.as_mut_ptr(), 16);
        }
        let sub = GUID::from_values(
            u32::from_le_bytes(guid_bytes[0..4].try_into().unwrap()),
            u16::from_le_bytes(guid_bytes[4..6].try_into().unwrap()),
            u16::from_le_bytes(guid_bytes[6..8].try_into().unwrap()),
            guid_bytes[8..16].try_into().unwrap(),
        );
        is_float = sub == IEEE_FLOAT_GUID;
    }
    WaveFormatInfo {
        channels,
        sample_rate,
        bits,
        block_align,
        is_float,
    }
}

fn capture_loop(dsp: Arc<Mutex<DspState>>, stop: Arc<AtomicBool>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    while !stop.load(Ordering::Relaxed) {
        let ok = run_single_session(&dsp, &stop);
        if !ok && let Ok(mut d) = dsp.lock() {
            d.latest = AudioFrameSnapshot::silent();
        }
        let mut waited = 0u32;
        while waited < 1200 && !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(40));
            waited += 40;
        }
    }

    unsafe {
        CoUninitialize();
    }
}

fn run_single_session(dsp: &Arc<Mutex<DspState>>, stop: &Arc<AtomicBool>) -> bool {
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(e) => e,
            Err(_) => return false,
        };

    let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) } {
        Ok(d) => d,
        Err(_) => return false,
    };

    let audio_client: IAudioClient = match unsafe { device.Activate(CLSCTX_ALL, None) } {
        Ok(c) => c,
        Err(_) => return false,
    };

    let fmt_ptr = match unsafe { audio_client.GetMixFormat() } {
        Ok(p) if !p.is_null() => p,
        _ => return false,
    };

    let wf = unsafe { parse_wave_format(fmt_ptr) };

    let init_res = unsafe {
        audio_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            1_000_000, // 100ms
            0,
            fmt_ptr,
            None,
        )
    };
    unsafe {
        CoTaskMemFree(Some(fmt_ptr.cast()));
    }
    if init_res.is_err() {
        return false;
    }

    let capture_client: IAudioCaptureClient = match unsafe { audio_client.GetService() } {
        Ok(c) => c,
        Err(_) => return false,
    };

    if unsafe { audio_client.Start() }.is_err() {
        return false;
    }

    let mut mono = vec![0.0f32; 4096];
    let mut silent_ticks = 0u32;

    while !stop.load(Ordering::Relaxed) {
        let mut packet_frames = match unsafe { capture_client.GetNextPacketSize() } {
            Ok(n) => n,
            Err(_) => break,
        };

        if packet_frames == 0 {
            silent_ticks += 1;
            if silent_ticks >= 4 {
                mono[..256].fill(0.0);
                if let Ok(mut d) = dsp.lock() {
                    let _ = d.process_mono(&mono[..256], wf.sample_rate);
                }
            }
            thread::sleep(Duration::from_millis(16));
            continue;
        }

        silent_ticks = 0;
        while packet_frames > 0 && !stop.load(Ordering::Relaxed) {
            let mut data_ptr = std::ptr::null_mut();
            let mut num_frames = 0u32;
            let mut flags = 0u32;
            let hr = unsafe {
                capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
            };
            if hr.is_err() {
                break;
            }

            let count = num_frames as usize;
            if count > 0 {
                if mono.len() < count {
                    mono.resize(count, 0.0);
                }
                let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                if is_silent || data_ptr.is_null() {
                    mono[..count].fill(0.0);
                } else {
                    let total_bytes = count * wf.block_align;
                    let raw = unsafe { std::slice::from_raw_parts(data_ptr, total_bytes) };
                    let ch = wf.channels;
                    for (f, out_s) in mono[..count].iter_mut().enumerate() {
                        let base = f * wf.block_align;
                        let mut sum = 0.0f64;
                        if wf.is_float && wf.bits == 32 {
                            for c in 0..ch {
                                let o = base + c * 4;
                                if o + 4 <= raw.len() {
                                    sum += f32::from_le_bytes(raw[o..o + 4].try_into().unwrap()) as f64;
                                }
                            }
                        } else if wf.bits == 16 {
                            for c in 0..ch {
                                let o = base + c * 2;
                                if o + 2 <= raw.len() {
                                    sum += i16::from_le_bytes(raw[o..o + 2].try_into().unwrap()) as f64 / 32768.0;
                                }
                            }
                        } else if wf.bits == 32 {
                            for c in 0..ch {
                                let o = base + c * 4;
                                if o + 4 <= raw.len() {
                                    sum += i32::from_le_bytes(raw[o..o + 4].try_into().unwrap()) as f64 / 2147483648.0;
                                }
                            }
                        }
                        *out_s = (sum / ch as f64) as f32;
                    }
                }
                if let Ok(mut d) = dsp.lock() {
                    let _ = d.process_mono(&mono[..count], wf.sample_rate);
                }
            }

            let _ = unsafe { capture_client.ReleaseBuffer(num_frames) };
            packet_frames = unsafe { capture_client.GetNextPacketSize() }.unwrap_or(0);
        }
    }

    let _ = unsafe { audio_client.Stop() };
    true
}
