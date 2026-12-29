//! Offline voice similarity. Only the inference worker owns the ONNX runtime.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};
use std::path::Path;

pub const PRIMARY_MODEL: &str = "3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx";
const CAMP: &str = "e6af4d4c444f3dab01d991bb9b7d5af98eb979e329f6c8880a19d5553561ed25";
const ERES: &str = "eda0bf86422a9725a3523d5a1d3d75dedf340664e0ba65cfc1c7b2a78b6cf0b5";

pub struct Encoder {
    model: SpeakerEmbeddingExtractor,
    tag: u8,
}

impl Encoder {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = std::fs::File::open(path)?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash)?;
        let digest = format!("{:x}", hash.finalize());
        let tag = match digest.as_str() {
            CAMP => 1,
            ERES => 2,
            _ => anyhow::bail!("unexpected voice model digest"),
        };
        let cfg = SpeakerEmbeddingExtractorConfig {
            model: Some(path.to_str().context("non UTF-8 model path")?.to_owned()),
            num_threads: 1,
            ..Default::default()
        };
        Ok(Self {
            model: SpeakerEmbeddingExtractor::create(&cfg)
                .context("could not create speaker encoder")?,
            tag,
        })
    }

    pub fn encode(&self, pcm: &[f32]) -> Result<Template> {
        ensure!(
            (8000..=480000).contains(&pcm.len()) && pcm.iter().all(|v| v.is_finite()),
            "invalid voice segment"
        );
        let active = pcm
            .as_chunks::<160>()
            .0
            .iter()
            .filter(|chunk| chunk.iter().map(|x| x * x).sum::<f32>() > 160. * 0.00001)
            .count();
        ensure!(active >= 35, "not enough sound to compare");
        let stream = self
            .model
            .create_stream()
            .context("could not allocate speech features")?;
        stream.accept_waveform(16000, pcm);
        stream.input_finished();
        ensure!(self.model.is_ready(&stream), "insufficient features");
        let mut vector = self
            .model
            .compute(&stream)
            .context("voice model returned no embedding")?;
        let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        ensure!(norm.is_finite() && norm > 1e-8, "invalid voice vector");
        for x in &mut vector {
            *x /= norm;
        }
        Ok(Template {
            vector,
            tag: self.tag,
        })
    }

    /// Require enough energy in each half and a consistent voice before
    /// deriving the stored template. No raw samples are retained.
    pub fn enroll(&self, pcm: &[f32]) -> Result<Template> {
        ensure!(pcm.len() >= 16000 * 4, "enrollment too short");
        let (left, right) = pcm.split_at(pcm.len() / 2);
        let first = self.encode(left)?;
        let second = self.encode(right)?;
        ensure!(
            first.similarity(&second).is_some_and(|score| score >= 0.43),
            "inconsistent enrollment halves"
        );
        self.encode(pcm)
    }

    pub fn decode(&self, bytes: &[u8]) -> Result<Template> {
        Template::from_bytes(bytes, self.model.dim() as usize, self.tag)
    }
}

pub struct Template {
    vector: Vec<f32>,
    tag: u8,
}
impl Template {
    fn from_bytes(bytes: &[u8], dimension: usize, tag: u8) -> Result<Self> {
        ensure!(
            bytes.len() == dimension * 4 + 5 && &bytes[..4] == b"MMV1" && bytes[4] == tag,
            "voice template was recorded with a different model"
        );
        let vector = bytes[5..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| f32::from_le_bytes(*v))
            .collect::<Vec<_>>();
        let norm = vector.iter().map(|v| v * v).sum::<f32>();
        ensure!((0.99..1.01).contains(&norm), "invalid voice template");
        Ok(Template { vector, tag })
    }
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = b"MMV1".to_vec();
        out.push(self.tag);
        for v in &self.vector {
            out.extend(v.to_le_bytes());
        }
        out
    }
    pub fn similarity(&self, other: &Self) -> Option<f32> {
        if self.tag != other.tag || self.vector.len() != other.vector.len() {
            return None;
        }
        let score = self
            .vector
            .iter()
            .zip(&other.vector)
            .map(|(a, b)| a * b)
            .sum::<f32>();
        score.is_finite().then_some(score.clamp(-1., 1.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_requires_the_same_encoder_and_normalized_finite_values() {
        let a = Template {
            vector: vec![0.6, 0.8],
            tag: 1,
        };
        let bytes = a.bytes();
        let b = Template::from_bytes(&bytes, 2, 1).unwrap();
        assert_eq!(b.similarity(&a), Some(1.));
        assert!(Template::from_bytes(&bytes, 2, 2).is_err());
        assert!(Template::from_bytes(&bytes, 1, 1).is_err());
        for n in 0..bytes.len() {
            assert!(Template::from_bytes(&bytes[..n], 2, 1).is_err());
        }
        for invalid in [f32::NAN, f32::INFINITY, 0., 5.] {
            let mut broken = bytes.clone();
            broken[5..9].copy_from_slice(&invalid.to_le_bytes());
            assert!(Template::from_bytes(&broken, 2, 1).is_err());
        }
        let other = Template {
            vector: vec![0.6, 0.8],
            tag: 2,
        };
        assert_eq!(other.similarity(&a), None);
    }

    #[test]
    fn unrecognized_model_is_rejected_before_inference() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(Encoder::open(&path).is_err());
    }
}
