//! Windows 声音播放器：内置合成音、自定义 wav（rodio）与系统事件音（winmm）。
//!
//! - 内置音效由程序合成，不引入来源不明的素材；
//! - 自定义 wav 走 rodio，受应用内音量控制；
//! - 系统事件音走 `PlaySound` 别名，音量跟随 Windows 提示音设置，应用内
//!   音量对它无效（设置页已注明）；
//! - 音频设备与解码都按需初始化，失败只返回错误，不影响通知送达。

use std::io::{BufReader, Cursor, Read, Seek};
use std::path::Path;

use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink};
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};

use crate::core::notify::Severity;
use crate::core::sound::{PlayError, SoundPlayback, SoundPlayer};

/// 内置音效的采样率（Hz），单声道 16 位 PCM。
pub const BUILTIN_SAMPLE_RATE: u32 = 44_100;

/// Windows 系统事件音别名（`SND_ALIAS`），按严重级别递增紧迫感。
pub fn system_event_alias(severity: Severity) -> &'static str {
    match severity {
        Severity::Reminder => "SystemNotification",
        Severity::Warning => "SystemExclamation",
        Severity::Urgent => "SystemHand",
    }
}

/// 实际播放器；`rodio` 输出流在首次播放内置/自定义音效时惰性打开。
pub struct SystemSoundPlayer {
    stream: Option<(OutputStream, OutputStreamHandle)>,
}

impl SystemSoundPlayer {
    pub fn new() -> Self {
        Self { stream: None }
    }

    /// 惰性打开默认音频输出；失败时可稍后重试（设备热插拔）。
    fn output(&mut self) -> Result<&OutputStreamHandle, PlayError> {
        if self.stream.is_none() {
            match OutputStream::try_default() {
                Ok(stream) => self.stream = Some(stream),
                Err(error) => {
                    return Err(PlayError::Device(format!("无法打开音频输出设备：{error}")))
                }
            }
        }
        Ok(&self.stream.as_ref().expect("刚确认输出流已打开").1)
    }

    /// 解码并异步播放一段 wav；音量 0–1。
    fn play_wav<R>(&mut self, source: R, volume: f32) -> Result<(), PlayError>
    where
        R: Read + Seek + Send + Sync + 'static,
    {
        let decoder = Decoder::new(source)
            .map_err(|error| PlayError::InvalidCustom(format!("wav 解码失败：{error}")))?;
        let handle = self.output()?;
        let sink = Sink::try_new(handle)
            .map_err(|error| PlayError::Device(format!("无法创建音频输出：{error}")))?;
        sink.set_volume(volume.clamp(0.0, 1.0));
        sink.append(decoder);
        // 分离后声音继续播完，播放线程不必等待时长。
        sink.detach();
        tracing::debug!(volume, "音频已开始异步播放");
        Ok(())
    }

    fn play_system_event(severity: Severity) -> Result<(), PlayError> {
        let alias = system_event_alias(severity);
        let wide: Vec<u16> = alias.encode_utf16().chain(std::iter::once(0)).collect();
        let played = unsafe {
            PlaySoundW(
                PCWSTR(wide.as_ptr()),
                None::<&windows::Win32::Foundation::HMODULE>,
                SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
            )
        };
        if played.as_bool() {
            tracing::debug!(alias, "系统事件音已开始异步播放");
            Ok(())
        } else {
            Err(PlayError::Failed(format!(
                "Windows 系统事件音播放失败：{alias}"
            )))
        }
    }
}

impl Default for SystemSoundPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundPlayer for SystemSoundPlayer {
    fn play(&mut self, playback: &SoundPlayback, volume: f32) -> Result<(), PlayError> {
        match playback {
            SoundPlayback::Builtin(severity) => {
                let wav = builtin_wav(*severity);
                self.play_wav(Cursor::new(wav), volume)
            }
            SoundPlayback::Custom(path) => {
                let file = std::fs::File::open(path).map_err(|error| {
                    PlayError::InvalidCustom(format!(
                        "无法读取自定义音效 {}：{error}",
                        path.display()
                    ))
                })?;
                self.play_wav(BufReader::new(file), volume)
            }
            SoundPlayback::SystemEvent(severity) => Self::play_system_event(*severity),
        }
    }
}

/// 内置短音：按严重级别合成的单声道 wav（计划 §5.5 的三个内置音效）。
///
/// 波形与时长固定、无随机成分，便于测试与听感一致。
pub fn builtin_wav(severity: Severity) -> Vec<u8> {
    // (频率 Hz, 时长 ms)，各段之间插入 40ms 静音。
    let notes: &[(f32, u32)] = match severity {
        Severity::Reminder => &[(880.0, 140)],
        Severity::Warning => &[(660.0, 90), (0.0, 40), (880.0, 130)],
        Severity::Urgent => &[
            (1046.5, 80),
            (0.0, 35),
            (880.0, 80),
            (0.0, 35),
            (1046.5, 140),
        ],
    };
    let mut samples = Vec::new();
    for &(frequency, millis) in notes {
        let count = (BUILTIN_SAMPLE_RATE as f32 * millis as f32 / 1000.0).round() as usize;
        if frequency <= 0.0 {
            samples.resize(samples.len() + count, 0i16);
            continue;
        }
        for index in 0..count {
            let t = index as f32 / BUILTIN_SAMPLE_RATE as f32;
            let phase = std::f32::consts::TAU * frequency * t;
            let envelope = envelope(index, count);
            samples.push((phase.sin() * envelope * 0.35 * i16::MAX as f32) as i16);
        }
    }
    encode_wav(&samples, BUILTIN_SAMPLE_RATE)
}

/// 8ms 淡入、30ms 淡出，避免爆音。
fn envelope(index: usize, len: usize) -> f32 {
    let attack = (BUILTIN_SAMPLE_RATE as f32 * 0.008).round() as usize;
    let release = (BUILTIN_SAMPLE_RATE as f32 * 0.030).round() as usize;
    let attack_gain = if attack == 0 {
        1.0
    } else {
        (index as f32 / attack as f32).min(1.0)
    };
    let release_gain = if release == 0 {
        1.0
    } else {
        ((len.saturating_sub(index)) as f32 / release as f32).min(1.0)
    };
    attack_gain.min(release_gain)
}

/// 16 位单声道 PCM wav 编码（RIFF/WAVE/fmt /data）。
pub fn encode_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let byte_rate = sample_rate * 2;
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// 自定义 wav 是否可读（设置页提示用；真正解码由播放器负责）。
#[cfg_attr(not(test), allow(dead_code))]
pub fn custom_wav_readable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn read_u16(bytes: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
    }

    fn read_u32(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    }

    #[test]
    fn system_event_aliases_follow_severity() {
        assert_eq!(system_event_alias(Severity::Reminder), "SystemNotification");
        assert_eq!(system_event_alias(Severity::Warning), "SystemExclamation");
        assert_eq!(system_event_alias(Severity::Urgent), "SystemHand");
    }

    #[test]
    fn builtin_wavs_have_valid_riff_headers() {
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            let wav = builtin_wav(severity);
            assert_eq!(&wav[0..4], b"RIFF", "{severity:?}");
            assert_eq!(&wav[8..12], b"WAVE", "{severity:?}");
            assert_eq!(&wav[12..16], b"fmt ", "{severity:?}");
            assert_eq!(&wav[36..40], b"data", "{severity:?}");
            assert_eq!(read_u32(&wav, 4) as usize + 8, wav.len(), "RIFF 长度");
            assert_eq!(read_u32(&wav, 24) as usize, BUILTIN_SAMPLE_RATE as usize);
            assert_eq!(read_u16(&wav, 22), 1, "单声道");
            assert_eq!(read_u16(&wav, 34), 16, "16 位采样");
            let data_len = read_u32(&wav, 40) as usize;
            assert_eq!(data_len + 44, wav.len(), "data 长度与文件一致");
            assert!(data_len > 0);
            // 0.1–0.6 秒，足够听清又不打扰。
            let seconds = data_len as f32 / 2.0 / BUILTIN_SAMPLE_RATE as f32;
            assert!((0.1..=0.6).contains(&seconds), "{severity:?} {seconds}s");
        }
    }

    #[test]
    fn builtin_tones_differ_between_severities() {
        assert_ne!(
            builtin_wav(Severity::Reminder),
            builtin_wav(Severity::Warning)
        );
        assert_ne!(
            builtin_wav(Severity::Warning),
            builtin_wav(Severity::Urgent)
        );
        assert_ne!(
            builtin_wav(Severity::Reminder),
            builtin_wav(Severity::Urgent)
        );
    }

    #[test]
    fn builtin_wav_starts_and_ends_with_a_fade() {
        let wav = builtin_wav(Severity::Reminder);
        let samples: Vec<i16> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        assert!(
            samples.first().copied().unwrap_or_default().abs() < 100,
            "淡入从接近静音开始"
        );
        assert!(
            samples.last().copied().unwrap_or_default().abs() < 100,
            "淡出到接近静音"
        );
        assert!(
            samples.iter().any(|sample| sample.abs() > 1_000),
            "应能听到有效波形"
        );
    }

    #[test]
    fn undecodable_custom_wav_reports_invalid_without_a_device() {
        let dir = TempDir::new("platform-sound-broken");
        let path = dir.path().join("broken.wav");
        std::fs::write(&path, b"definitely not a wav").expect("写入损坏文件");
        let mut player = SystemSoundPlayer::new();
        let error = player
            .play(&SoundPlayback::Custom(path.clone()), 0.8)
            .expect_err("损坏 wav 应返回错误");
        assert!(matches!(error, PlayError::InvalidCustom(_)), "{error:?}");
    }

    #[test]
    fn missing_custom_wav_reports_invalid() {
        let mut player = SystemSoundPlayer::new();
        let error = player
            .play(
                &SoundPlayback::Custom(std::path::PathBuf::from(r"D:\missing\x.wav")),
                0.8,
            )
            .expect_err("缺失文件应返回错误");
        assert!(matches!(error, PlayError::InvalidCustom(_)), "{error:?}");
    }

    #[test]
    fn custom_wav_readable_checks_the_file_system() {
        let dir = TempDir::new("platform-sound-readable");
        let path = dir.path().join("ok.wav");
        assert!(!custom_wav_readable(&path));
        std::fs::write(&path, b"x").expect("写入占位文件");
        assert!(custom_wav_readable(&path));
    }
}
