//! Sound banks (VAB) to WAV, and disc streams (XA music, STR video) encoded by ffmpeg.
use crate::disc::*;
use anyhow::{Context, Result, ensure};
use ok_converter_common::psx::{Pcm, decode_xa};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub struct Sound {
    pub program: usize,
    pub note: u8,
    pub rate: u32,
    pub samples: Vec<i16>,
}

/// Decodes 16-byte ADPCM blocks up to the end marker.
fn adpcm(d: &[u8]) -> Vec<i16> {
    const F: [[i32; 2]; 5] = [[0, 0], [60, 0], [115, -52], [98, -55], [122, -60]];
    let (mut a, mut b, mut out) = (0i32, 0i32, vec![]);
    for block in d.as_chunks::<16>().0 {
        let (shift, f) = ((block[0] & 15).min(12), F[(block[0] >> 4).min(4) as usize]);
        for i in 0..28 {
            let n = (block[2 + i / 2] >> (i % 2 * 4) & 15) as i32;
            let v = ((n << 28 >> 16 >> shift) + ((a * f[0] + b * f[1] + 32) >> 6)).clamp(-32768, 32767);
            (b, a) = (a, v);
            out.push(v as i16);
        }
        if block[1] & 1 != 0 {
            break;
        }
    }
    out
}

/// Every sound of every bank in an archive. Sample data is stored apart from its bank's header, always on a sector boundary.
pub fn banks(d: &[u8]) -> Vec<(usize, Result<Vec<Sound>>)> {
    (0..d.len().saturating_sub(4))
        .step_by(2048)
        .filter(|&o| d[o..].starts_with(b"pBAV"))
        .map(|o| (o, bank(d, o)))
        .collect()
}

fn bank(d: &[u8], o: usize) -> Result<Vec<Sound>> {
    ensure!(o + 2592 <= d.len(), "sound bank is truncated");
    let (programs, vags) = (u16le(d, o + 18) as usize, u16le(d, o + 22) as usize);
    let sizes_at = o + 32 + 2048 + programs * 512;
    ensure!(programs <= 128 && vags < 256 && sizes_at + 512 <= d.len(), "bad sound bank header");
    let mut at = 0;
    let spans: Vec<(usize, usize)> = (1..=vags)
        .map(|i| {
            let n = u16le(d, sizes_at + i * 2) as usize * 8;
            at += n;
            (at - n, n)
        })
        .collect();
    // Each sample starts with an empty block and ends with a block flagged as last.
    let fits = |base: usize| {
        spans.iter().all(|&(a, n)| {
            n == 0
                || (n >= 16
                    && base + a + n <= d.len()
                    && d[base + a..base + a + 16] == [0; 16]
                    && matches!(d[base + a + n - 15], 1 | 3 | 7))
        })
    };
    let base = (0..d.len())
        .step_by(2048)
        .find(|&b| d[b..].starts_with(&[0; 16]) && fits(b))
        .context("sample data was not found")?;
    let (mut out, mut seen) = (vec![], BTreeSet::new());
    for p in 0..programs {
        for t in 0..16 {
            let tone = &d[o + 2080 + p * 512 + t * 32..][..32];
            let (centre, shift, low, high, vag) = (tone[4] as f64, tone[5] as f64, tone[6], tone[7], i16le(tone, 22));
            if vag < 1 || vag as usize > vags {
                continue;
            }
            // Most tones cover a single note; wide ones are taken at the standard note 60.
            let note = if (low..=high).contains(&60) { 60 } else { low };
            let rate = (44100.0 * 2f64.powf((note as f64 - centre + shift / 128.0) / 12.0)).round() as u32;
            let (a, n) = spans[vag as usize - 1];
            if n > 0 && seen.insert((vag, rate)) {
                out.push(Sound { program: p, note, rate, samples: adpcm(&d[base + a..base + a + n]) });
            }
        }
    }
    Ok(out)
}

pub fn wav(s: &Sound) -> Vec<u8> {
    let n = s.samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + n as usize);
    w.extend(b"RIFF");
    w.extend((36 + n).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(s.rate.to_le_bytes());
    w.extend((s.rate * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(n.to_le_bytes());
    for v in &s.samples {
        w.extend(v.to_le_bytes());
    }
    w
}

/// Runs ffmpeg on `input` and gives what it writes to its standard output.
fn ffmpeg(input: &[u8], args: &[&str]) -> Result<Vec<u8>> {
    let mut p = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot run ffmpeg")?;
    let mut stdin = p.stdin.take().context("ffmpeg has no input")?;
    let result = std::thread::scope(|s| {
        s.spawn(move || stdin.write_all(input));
        p.wait_with_output()
    })?;
    let message = String::from_utf8_lossy(&result.stderr);
    ensure!(result.status.success(), "ffmpeg: {}", message.lines().next().unwrap_or("failed"));
    Ok(result.stdout)
}

/// The sectors of each XA channel.
pub fn channels(sectors: &[u8]) -> Result<BTreeMap<u8, Vec<Vec<u8>>>> {
    let mut channels: BTreeMap<u8, Vec<Vec<u8>>> = BTreeMap::new();
    for s in sectors.as_chunks::<SECTOR>().0.iter().filter(|s| s[18] & 4 != 0) {
        channels.entry(s[17]).or_default().push(s.to_vec());
    }
    ensure!(!channels.is_empty(), "no audio sectors");
    Ok(channels)
}

/// A channel's music without the silence that pads the channels to equal length; `None` if it is all silence.
pub fn track(sectors: &[Vec<u8>]) -> Result<Option<Pcm>> {
    let mut pcm = decode_xa(sectors)?;
    pcm.samples.truncate(trim(&pcm.samples, pcm.channels as usize).len());
    Ok((pcm.samples.len() >= pcm.rate as usize / 2).then_some(pcm))
}

/// The music of each XA channel as Ogg Opus.
pub fn music(sectors: &[u8]) -> Result<Vec<(u8, Vec<u8>)>> {
    let encoded: Result<Vec<_>> = channels(sectors)?
        .into_par_iter()
        .map(|(channel, sectors)| {
            let Some(pcm) = track(&sectors)? else { return Ok(None) };
            let bytes: Vec<u8> = pcm.samples.iter().flat_map(|v| v.to_le_bytes()).collect();
            let (rate, count) = (pcm.rate.to_string(), pcm.channels.to_string());
            let input = ["-f", "s16le", "-ar", &rate, "-ac", &count, "-i", "pipe:0"];
            let output = ["-c:a", "libopus", "-b:a", "128k", "-fflags", "+bitexact", "-f", "ogg", "pipe:1"];
            Ok(Some((channel, ffmpeg(&bytes, &[&input[..], &output[..]].concat())?)))
        })
        .collect();
    Ok(encoded?.into_iter().flatten().collect())
}

/// The samples up to the last one louder than -60 dB, in whole frames.
fn trim(samples: &[i16], channels: usize) -> &[i16] {
    let end = samples.iter().rposition(|v| v.unsigned_abs() > 32).map_or(0, |i| i + 1);
    &samples[..end.next_multiple_of(channels).min(samples.len())]
}

/// A movie as MP4 (H.264 and AAC). `scratch` is a file to write it to first: MP4 cannot go through a pipe.
pub fn video(mut sectors: Vec<u8>, scratch: &Path) -> Result<Vec<u8>> {
    // Some movies store the number of sectors where the size of the frame in bytes belongs.
    for s in sectors.as_chunks_mut::<SECTOR>().0.iter_mut().filter(|s| s[24..28] == [0x60, 1, 1, 0x80]) {
        let count = u16le(s, 30) as u32;
        if u32le(s, 36) <= count {
            s[36..40].copy_from_slice(&(count * 2016).to_le_bytes());
        }
    }
    let file = scratch.to_string_lossy();
    let args = [
        "-f",
        "psxstr",
        "-i",
        "pipe:0",
        "-c:v",
        "libx264",
        "-crf",
        "18",
        "-preset",
        "slow",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "160k",
        "-movflags",
        "+faststart",
        &file,
    ];
    let made = ffmpeg(&sectors, &args).and_then(|_| Ok(std::fs::read(scratch)?));
    let _ = std::fs::remove_file(scratch);
    made
}

#[cfg(test)]
mod tests {
    #[test]
    fn trailing_silence_is_cut_in_whole_frames() {
        assert_eq!(super::trim(&[0, 0, 500, 0, 3, -3, 0, 0], 2), [0, 0, 500, 0]);
        assert!(super::trim(&[1, -1], 2).is_empty());
    }
    #[test]
    fn adpcm_decodes_and_stops_at_the_end_marker() {
        // Shift 12, no filter: nibbles 1 and -1; the second block must not be read.
        let mut d = vec![0x0c, 1];
        d.extend([0xf1; 14]);
        d.extend([0x77; 16]);
        let s = super::adpcm(&d);
        assert_eq!((s.len(), s[0], s[1]), (28, 1, -1));
    }
}
