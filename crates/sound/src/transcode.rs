//! Turn an imported MP3 or Ogg sound into the WAV the player plays (spec 20).
//!
//! # Why transcode at import time
//!
//! Playback hands a WAV buffer to `PlaySoundW`, which plays PCM and nothing else, and
//! the sound library is looked up as `<id>.wav`. An imported MP3 or Ogg was accepted
//! by the asset validator and then never selectable and never audible. Converting
//! once, when the user imports, keeps the player simple and makes the length known
//! from a WAV header, so the one-sound-at-a-time gate works for every import.
//!
//! # Limits
//!
//! A notification sound is short. Anything longer than [`MAX_SECONDS`] is refused
//! rather than expanded into a large PCM file: an hour-long MP3 imported by mistake
//! would otherwise become a gigabyte on disk.

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// The longest sound that will be converted.
pub const MAX_SECONDS: u64 = 30;

/// Why a file could not be converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscodeError {
    /// The bytes are not a format this build decodes.
    Unsupported(String),
    /// The file decoded to nothing.
    Empty,
    /// The sound is longer than [`MAX_SECONDS`].
    TooLong {
        /// How many seconds were decoded before stopping.
        seconds: u64,
    },
}

impl std::fmt::Display for TranscodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TranscodeError::Unsupported(why) => write!(f, "cannot decode this sound: {why}"),
            TranscodeError::Empty => write!(f, "the sound contains no audio"),
            TranscodeError::TooLong { seconds } => write!(
                f,
                "the sound is longer than {MAX_SECONDS} seconds (at least {seconds}); a notification sound should be short"
            ),
        }
    }
}

impl std::error::Error for TranscodeError {}

/// Decode MP3, Ogg Vorbis or WAV bytes into a 16-bit PCM WAV file.
pub fn to_wav(bytes: &[u8]) -> Result<Vec<u8>, TranscodeError> {
    let stream = MediaSourceStream::new(
        Box::new(std::io::Cursor::new(bytes.to_vec())),
        Default::default(),
    );
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| TranscodeError::Unsupported(e.to_string()))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| TranscodeError::Unsupported("no audio track".to_string()))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| TranscodeError::Unsupported(e.to_string()))?;

    let mut samples: Vec<i16> = Vec::new();
    let mut rate = 0u32;
    let mut channels = 0usize;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            // End of stream is reported as an I/O error by the demuxers.
            Err(DecodeError::IoError(_)) | Err(DecodeError::ResetRequired) => break,
            Err(e) => return Err(TranscodeError::Unsupported(e.to_string())),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // One corrupt frame is skipped, as every player does.
            Err(DecodeError::DecodeError(_)) => continue,
            Err(e) => return Err(TranscodeError::Unsupported(e.to_string())),
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        channels = spec.channels.count();
        let mut buffer = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        samples.extend_from_slice(buffer.samples());

        if rate > 0 && channels > 0 {
            let seconds = samples.len() as u64 / (u64::from(rate) * channels as u64);
            if seconds > MAX_SECONDS {
                return Err(TranscodeError::TooLong { seconds });
            }
        }
    }

    if samples.is_empty() || rate == 0 || channels == 0 {
        return Err(TranscodeError::Empty);
    }
    Ok(wav_bytes(&samples, rate, channels as u16))
}

/// A canonical 44-byte-header PCM WAV.
fn wav_bytes(samples: &[i16], rate: u32, channels: u16) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let block_align = channels * 2;
    let byte_rate = rate * u32::from(block_align);
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MP3: &[u8] = include_bytes!("../tests/fixtures/beep.mp3");
    const OGG: &[u8] = include_bytes!("../tests/fixtures/beep.ogg");

    fn assert_about(ms: Option<u64>, expected: u64) {
        let ms = ms.expect("a length");
        assert!(
            ms.abs_diff(expected) <= 80,
            "expected about {expected} ms, got {ms}"
        );
    }

    #[test]
    fn an_mp3_becomes_a_wav_of_the_same_length() {
        let wav = to_wav(MP3).expect("decodes");
        assert_eq!(&wav[0..4], b"RIFF");
        // ffprobe reports 548 ms including the encoder's padding; half a second of
        // tone was encoded.
        assert_about(crate::duration::wav_ms(&wav), 520);
    }

    #[test]
    fn an_ogg_vorbis_becomes_a_wav_of_the_same_length() {
        let wav = to_wav(OGG).expect("decodes");
        assert_about(crate::duration::wav_ms(&wav), 500);
        // Stereo survives.
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 2);
    }

    #[test]
    fn real_files_are_measured_without_decoding() {
        assert_about(crate::duration::duration_ms(MP3), 520);
        assert_about(crate::duration::duration_ms(OGG), 500);
    }

    #[test]
    fn text_is_rejected_as_a_sound() {
        assert!(matches!(
            to_wav(b"definitely not audio, just some words in a file"),
            Err(TranscodeError::Unsupported(_))
        ));
    }
}
