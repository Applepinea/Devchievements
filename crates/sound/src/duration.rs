//! How long a sound file plays, read from its own bytes (WAV, MP3, Ogg).
//!
//! # Why this exists
//!
//! The desktop plays one sound at a time and waits for it to finish before starting
//! the next (spec 16.6), which needs the length. Only WAV headers used to be read, so
//! an imported MP3 or Ogg had "unknown length", no wait, and could be cut off by the
//! next notification -- the bug the wait was written to fix.
//!
//! # What it does not do
//!
//! Decode audio. Every format here states its length in headers or frame headers;
//! reading those is a few hundred lines of arithmetic with no codec and no unsafe
//! code, and a file it cannot read simply reports `None` (the caller then plays without
//! a wait, which is the old behaviour, never a hang).

/// Duration in milliseconds, or `None` if the bytes are not a format this reads.
pub fn duration_ms(bytes: &[u8]) -> Option<u64> {
    if bytes.starts_with(b"RIFF") {
        return wav_ms(bytes);
    }
    if bytes.starts_with(b"OggS") {
        return ogg_ms(bytes);
    }
    mp3_ms(bytes)
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// WAV: `data` length divided by the `fmt ` byte rate.
pub fn wav_ms(wav: &[u8]) -> Option<u64> {
    if wav.len() < 44 || wav.get(0..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut offset = 12;
    let mut byte_rate = 0u32;
    while offset + 8 <= wav.len() {
        let id = wav.get(offset..offset + 4)?;
        let size = u32_le(wav, offset + 4)? as usize;
        let body = offset + 8;
        if id == b"fmt " {
            byte_rate = u32_le(wav, body + 8).unwrap_or(0);
        }
        if id == b"data" {
            if byte_rate == 0 {
                return None;
            }
            // A truncated file plays only what it has.
            let present = size.min(wav.len().saturating_sub(body)) as u64;
            return Some(present * 1000 / u64::from(byte_rate));
        }
        // Chunks are padded to an even length.
        offset = body.checked_add(size)?.checked_add(size % 2)?;
    }
    None
}

/// Length of an ID3v2 tag at the start, including its header and footer.
fn id3v2_len(bytes: &[u8]) -> usize {
    if bytes.len() < 10 || &bytes[0..3] != b"ID3" {
        return 0;
    }
    // Sizes are "syncsafe": seven bits per byte.
    let size = bytes[6..10]
        .iter()
        .fold(0usize, |acc, b| (acc << 7) | usize::from(b & 0x7f));
    let footer = if bytes[5] & 0x10 != 0 { 10 } else { 0 };
    10 + size + footer
}

/// One parsed MPEG audio frame header.
struct Frame {
    length: usize,
    samples: u32,
    sample_rate: u32,
}

fn mpeg_frame(header: [u8; 4]) -> Option<Frame> {
    if header[0] != 0xff || header[1] & 0xe0 != 0xe0 {
        return None;
    }
    // 0 = MPEG 2.5, 2 = MPEG 2, 3 = MPEG 1 (1 is reserved).
    let version = (header[1] >> 3) & 0x03;
    // 1 = Layer III, 2 = Layer II, 3 = Layer I (0 is reserved).
    let layer = (header[1] >> 1) & 0x03;
    let bitrate_index = usize::from(header[2] >> 4);
    let rate_index = usize::from((header[2] >> 2) & 0x03);
    let padding = usize::from((header[2] >> 1) & 0x01);
    if version == 1 || layer == 0 || bitrate_index == 0 || bitrate_index == 15 || rate_index == 3 {
        return None;
    }

    const RATES: [[u32; 3]; 4] = [
        [11_025, 12_000, 8_000],  // MPEG 2.5
        [0, 0, 0],                // reserved
        [22_050, 24_000, 16_000], // MPEG 2
        [44_100, 48_000, 32_000], // MPEG 1
    ];
    let sample_rate = RATES[usize::from(version)][rate_index];

    const V1_L1: [u32; 15] = [
        0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
    ];
    const V1_L2: [u32; 15] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
    ];
    const V1_L3: [u32; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const V2_L1: [u32; 15] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
    ];
    const V2_L23: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let mpeg1 = version == 3;
    let kbps = match (mpeg1, layer) {
        (true, 3) => V1_L1[bitrate_index],
        (true, 2) => V1_L2[bitrate_index],
        (true, _) => V1_L3[bitrate_index],
        (false, 3) => V2_L1[bitrate_index],
        (false, _) => V2_L23[bitrate_index],
    };
    let bitrate = kbps * 1000;

    let (samples, length) = match layer {
        3 => (384, ((12 * bitrate / sample_rate) as usize + padding) * 4),
        2 => (1152, (144 * bitrate / sample_rate) as usize + padding),
        _ if mpeg1 => (1152, (144 * bitrate / sample_rate) as usize + padding),
        _ => (576, (72 * bitrate / sample_rate) as usize + padding),
    };
    if length < 4 {
        return None;
    }
    Some(Frame {
        length,
        samples,
        sample_rate,
    })
}

/// MP3 (MPEG audio): the sum of every frame's samples.
///
/// Walking every frame is exact for both constant and variable bitrate and costs
/// nothing for a notification sound of a few hundred kilobytes.
pub fn mp3_ms(bytes: &[u8]) -> Option<u64> {
    let mut offset = id3v2_len(bytes);
    // Tolerate a little junk before the first frame, never a whole file of it.
    let search_end = offset.saturating_add(4096).min(bytes.len());
    while offset + 4 <= search_end {
        let header = [
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ];
        if mpeg_frame(header).is_some() {
            break;
        }
        offset += 1;
    }

    let mut samples: u64 = 0;
    let mut sample_rate = 0u32;
    let mut frames = 0u32;
    while offset + 4 <= bytes.len() {
        let header = [
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ];
        let Some(frame) = mpeg_frame(header) else {
            // An ID3v1 tag or trailing junk ends the stream.
            break;
        };
        if sample_rate == 0 {
            sample_rate = frame.sample_rate;
        }
        samples += u64::from(frame.samples);
        frames += 1;
        offset += frame.length;
    }
    // One stray sync word is not an MP3.
    if frames < 2 || sample_rate == 0 {
        return None;
    }
    Some(samples * 1000 / u64::from(sample_rate))
}

/// Ogg (Vorbis or Opus): the last page's granule position over the sample rate.
pub fn ogg_ms(bytes: &[u8]) -> Option<u64> {
    // The identification header is the first packet of the first page.
    let segments = usize::from(*bytes.get(26)?);
    let packet = 27 + segments;
    let (rate, pre_skip) = if bytes.get(packet..packet + 7)? == b"\x01vorbis" {
        (u64::from(u32_le(bytes, packet + 12)?), 0u64)
    } else if bytes.get(packet..packet + 8)? == b"OpusHead" {
        // Opus granules always count 48 kHz samples, whatever the input rate was.
        let skip = bytes.get(packet + 10..packet + 12)?;
        (48_000, u64::from(u16::from_le_bytes([skip[0], skip[1]])))
    } else {
        return None;
    };
    if rate == 0 {
        return None;
    }

    // The last page with a real granule position. Searching backwards keeps this
    // linear in the tail rather than in the whole file.
    let mut at = bytes.len().checked_sub(27)?;
    loop {
        if bytes.get(at..at + 4)? == b"OggS" {
            let granule = bytes.get(at + 6..at + 14)?;
            let value = i64::from_le_bytes([
                granule[0], granule[1], granule[2], granule[3], granule[4], granule[5], granule[6],
                granule[7],
            ]);
            if value > 0 {
                let samples = (value as u64).saturating_sub(pre_skip);
                return Some(samples * 1000 / rate);
            }
        }
        at = at.checked_sub(1)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(samples: usize) -> Vec<u8> {
        // 22.05 kHz, mono, 8-bit: byte rate 22050.
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + samples) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&22_050u32.to_le_bytes());
        out.extend_from_slice(&22_050u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(samples as u32).to_le_bytes());
        out.extend(std::iter::repeat_n(128u8, samples));
        out
    }

    #[test]
    fn a_wav_is_measured_from_its_header() {
        assert_eq!(duration_ms(&wav(22_050)), Some(1000));
        assert_eq!(duration_ms(&wav(11_025)), Some(500));
    }

    /// `n` MPEG-1 Layer III frames at 128 kbps, 44.1 kHz, no padding.
    fn mp3(n: usize, id3: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if id3 {
            out.extend_from_slice(b"ID3\x04\x00\x00\x00\x00\x00\x0a");
            out.extend_from_slice(&[0u8; 10]);
        }
        let length = 144 * 128_000 / 44_100; // 417 bytes
        for _ in 0..n {
            let mut frame = vec![0u8; length];
            frame[0] = 0xff;
            frame[1] = 0xfb; // MPEG-1, Layer III, no CRC
            frame[2] = 0x90; // 128 kbps, 44.1 kHz, no padding
            frame[3] = 0x00;
            out.extend_from_slice(&frame);
        }
        out.extend_from_slice(b"TAG");
        out.extend_from_slice(&[0u8; 125]);
        out
    }

    #[test]
    fn an_mp3_is_the_sum_of_its_frames() {
        // 38 frames x 1152 samples / 44100 Hz = 992.65 ms.
        assert_eq!(duration_ms(&mp3(38, false)), Some(992));
        assert_eq!(
            duration_ms(&mp3(38, true)),
            Some(992),
            "an ID3v2 tag is skipped"
        );
    }

    #[test]
    fn a_single_sync_word_is_rejected_as_mp3() {
        assert_eq!(duration_ms(&mp3(1, false)), None);
        assert_eq!(duration_ms(b"plain text that is not audio"), None);
    }

    fn ogg_page(granule: i64, packet: &[u8]) -> Vec<u8> {
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0);
        page.push(0);
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&[0u8; 12]); // serial, sequence, checksum
        page.push(1);
        page.push(packet.len() as u8);
        page.extend_from_slice(packet);
        page
    }

    #[test]
    fn an_ogg_vorbis_is_its_last_granule_over_its_rate() {
        let mut id = b"\x01vorbis".to_vec();
        id.extend_from_slice(&0u32.to_le_bytes()); // version
        id.push(2); // channels
        id.extend_from_slice(&44_100u32.to_le_bytes());
        id.extend_from_slice(&[0u8; 14]);
        let mut file = ogg_page(0, &id);
        file.extend(ogg_page(22_050, &[0u8; 10]));
        file.extend(ogg_page(66_150, &[0u8; 10]));
        assert_eq!(duration_ms(&file), Some(1500));
    }

    #[test]
    fn an_opus_counts_48khz_minus_its_pre_skip() {
        let mut head = b"OpusHead".to_vec();
        head.push(1); // version
        head.push(2); // channels
        head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&[0u8; 3]);
        let mut file = ogg_page(0, &head);
        file.extend(ogg_page(48_312, &[0u8; 10]));
        assert_eq!(duration_ms(&file), Some(1000));
    }

    #[test]
    fn an_ogg_with_an_unknown_codec_reports_nothing() {
        let file = ogg_page(1000, b"\x7fFLAC....");
        assert_eq!(duration_ms(&file), None);
    }
}
