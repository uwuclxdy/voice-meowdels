//! The letter-to-sound model, a small transformer stored as int8 rows.
//! Its arithmetic follows the 4-lane float order of the Dart reader, because
//! the beam search has to choose the same readings.

use std::sync::Arc;

use crate::sounds::base_phone;

const LETTERS: usize = 28;
const PLACES: usize = 48;
const OUTPUTS: usize = 3 + 69;
const START: usize = 1;
const END: usize = 2;
const BEAM: usize = 4;
const MAX_LETTERS: usize = 20;

pub(crate) struct G2p {
    heads: usize,
    letters: Mat,
    letter_places: Mat,
    phones: Mat,
    phone_places: Mat,
    encoder: Vec<Layer>,
    decoder: Vec<Layer>,
    encoder_norm: Norm,
    decoder_norm: Norm,
    out: Linear,
}

struct Mat {
    cols: usize,
    data: Vec<f32>,
}

impl Mat {
    fn row(&self, row: usize) -> &[f32] {
        &self.data[row * self.cols..(row + 1) * self.cols]
    }
}

fn wide_sum(lanes: &[f32; 4]) -> f64 {
    lanes.iter().copied().map(f64::from).sum()
}

struct Linear {
    weights: Mat,
    bias: Vec<f32>,
}

impl Linear {
    #[expect(
        clippy::suboptimal_flops,
        reason = "the lanes round one operation at a time as the reader does"
    )]
    fn apply(&self, x: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.bias.len());
        for (row, &bias) in self.bias.iter().enumerate() {
            let mut lanes = [0.0f32; 8];
            let weights = self.weights.row(row).as_chunks::<8>().0;
            for (w, x) in weights.iter().zip(x.as_chunks::<8>().0) {
                for lane in 0..8 {
                    lanes[lane] += w[lane] * x[lane];
                }
            }
            let sums = std::array::from_fn(|lane| lanes[lane] + lanes[lane + 4]);
            out.push((wide_sum(&sums) + f64::from(bias)) as f32);
        }
        out
    }
}

struct Norm {
    gain: Vec<f32>,
    bias: Vec<f32>,
}

impl Norm {
    #[expect(
        clippy::suboptimal_flops,
        reason = "the lanes round one operation at a time as the reader does"
    )]
    fn apply(&self, x: &[f32]) -> Vec<f32> {
        let average = |of: &dyn Fn(f32) -> f32| {
            let mut lanes = [0.0f32; 4];
            for chunk in x.as_chunks::<4>().0 {
                for lane in 0..4 {
                    lanes[lane] += of(chunk[lane]);
                }
            }
            wide_sum(&lanes) / x.len() as f64
        };
        let mean = average(&|v| v) as f32;
        let scale = (1.0 / (average(&|v| (v - mean) * (v - mean)) + 1e-5).sqrt()) as f32;
        x.iter()
            .zip(self.gain.iter().zip(&self.bias))
            .map(|(&v, (&gain, &bias))| (v - mean) * scale * gain + bias)
            .collect()
    }
}

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
}

/// The key and the value of each state seen so far.
type Memory = Vec<(Arc<[f32]>, Arc<[f32]>)>;

impl Attention {
    fn remember(&self, state: &[f32]) -> (Arc<[f32]>, Arc<[f32]>) {
        (self.key.apply(state).into(), self.value.apply(state).into())
    }

    #[expect(
        clippy::suboptimal_flops,
        reason = "the lanes round one operation at a time as the reader does"
    )]
    fn call(&self, x: &[f32], heads: usize, memory: &Memory) -> Vec<f32> {
        let query = self.query.apply(x);
        let width = query.len() / heads;
        let scale = 1.0 / (width as f64).sqrt();
        let mut out = vec![0.0f32; query.len()];
        for head in (0..query.len()).step_by(width) {
            let head = head..head + width;
            let mut weights: Vec<f64> = memory
                .iter()
                .map(|(key, _)| {
                    let mut dot = [0.0f32; 4];
                    let key = key[head.clone()].as_chunks::<4>().0;
                    for (q, k) in query[head.clone()].as_chunks::<4>().0.iter().zip(key) {
                        for lane in 0..4 {
                            dot[lane] += q[lane] * k[lane];
                        }
                    }
                    wide_sum(&dot) * scale
                })
                .collect();
            let top = weights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            for weight in &mut weights {
                *weight = (*weight - top).exp();
            }
            let sum: f64 = weights.iter().sum();
            for (weight, (_, value)) in weights.iter().zip(memory) {
                let weight = (weight / sum) as f32;
                for (slot, v) in out[head.clone()].iter_mut().zip(&value[head.clone()]) {
                    *slot += v * weight;
                }
            }
        }
        self.out.apply(&out)
    }
}

struct Layer {
    norm: Norm,
    own: Attention,
    /// Attention to the letters, in the decoder alone.
    cross: Option<(Norm, Attention)>,
    feed_norm: Norm,
    up: Linear,
    down: Linear,
}

fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x + y).collect()
}

impl Layer {
    fn encode(&self, states: &[Vec<f32>], heads: usize) -> Vec<Vec<f32>> {
        let normed: Vec<_> = states.iter().map(|v| self.norm.apply(v)).collect();
        let memory = normed.iter().map(|v| self.own.remember(v)).collect();
        states
            .iter()
            .zip(&normed)
            .map(|(state, v)| self.feed(&add(state, &self.own.call(v, heads, &memory))))
            .collect()
    }

    fn decode(&self, x: &[f32], heads: usize, own: &mut Memory, letters: &Memory) -> Vec<f32> {
        let normed = self.norm.apply(x);
        own.push(self.own.remember(&normed));
        let mut x = add(x, &self.own.call(&normed, heads, own));
        if let Some((norm, cross)) = &self.cross {
            x = add(&x, &cross.call(&norm.apply(&x), heads, letters));
        }
        self.feed(&x)
    }

    fn feed(&self, x: &[f32]) -> Vec<f32> {
        let mut hidden = self.up.apply(&self.feed_norm.apply(x));
        for v in &mut hidden {
            if *v < 0.0 {
                *v = 0.0;
            }
        }
        add(x, &self.down.apply(&hidden))
    }
}

/// Reads the file from front to back; `None` is a file that ends too early.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(taken)
    }

    fn floats(&mut self, n: usize) -> Option<Vec<f32>> {
        let cells = self.take(n.checked_mul(4)?)?.as_chunks::<4>().0;
        Some(cells.iter().map(|c| f32::from_le_bytes(*c)).collect())
    }

    fn matrix(&mut self, rows: usize, cols: usize) -> Option<Mat> {
        let scales = self.floats(rows)?;
        let cells = self.take(rows.checked_mul(cols)?)?;
        let data = cells
            .chunks_exact(cols)
            .zip(scales)
            .flat_map(|(row, scale)| row.iter().map(move |&c| f32::from(c.cast_signed()) * scale))
            .collect();
        Some(Mat { cols, data })
    }

    fn linear(&mut self, inputs: usize, outputs: usize) -> Option<Linear> {
        Some(Linear {
            weights: self.matrix(outputs, inputs)?,
            bias: self.floats(outputs)?,
        })
    }

    fn norm(&mut self, d: usize) -> Option<Norm> {
        Some(Norm {
            gain: self.floats(d)?,
            bias: self.floats(d)?,
        })
    }

    fn attention(&mut self, d: usize) -> Option<Attention> {
        Some(Attention {
            query: self.linear(d, d)?,
            key: self.linear(d, d)?,
            value: self.linear(d, d)?,
            out: self.linear(d, d)?,
        })
    }

    fn layer(&mut self, d: usize, ff: usize, decoder: bool) -> Option<Layer> {
        Some(Layer {
            norm: self.norm(d)?,
            own: self.attention(d)?,
            cross: if decoder {
                Some((self.norm(d)?, self.attention(d)?))
            } else {
                None
            },
            feed_norm: self.norm(d)?,
            up: self.linear(d, ff)?,
            down: self.linear(ff, d)?,
        })
    }
}

#[derive(serde::Deserialize)]
struct Config {
    d: usize,
    heads: usize,
    ff: usize,
    enc: usize,
    dec: usize,
}

/// Read the model. `None` is a file that is cut, too long or of another layout.
pub(crate) fn load(bytes: &[u8]) -> Option<G2p> {
    let mut reader = Reader(bytes);
    let head_len = u32::from_le_bytes(*reader.take(4)?.first_chunk()?);
    let head = reader.take(usize::try_from(head_len).ok()?)?;
    let Config {
        d,
        heads,
        ff,
        enc,
        dec,
    } = serde_json::from_slice(head).ok()?;
    let fits = |n: usize| n != 0 && n.is_multiple_of(8);
    if heads == 0 || !d.is_multiple_of(heads) || !fits(d / heads) || !fits(ff) {
        return None;
    }
    let model = G2p {
        heads,
        letters: reader.matrix(LETTERS, d)?,
        letter_places: reader.matrix(PLACES, d)?,
        phones: reader.matrix(OUTPUTS, d)?,
        phone_places: reader.matrix(PLACES, d)?,
        encoder: (0..enc)
            .map(|_| reader.layer(d, ff, false))
            .collect::<Option<_>>()?,
        decoder: (0..dec)
            .map(|_| reader.layer(d, ff, true))
            .collect::<Option<_>>()?,
        encoder_norm: reader.norm(d)?,
        decoder_norm: reader.norm(d)?,
        out: reader.linear(d, OUTPUTS)?,
    };
    reader.0.is_empty().then_some(model)
}

/// One reading that the search still follows.
struct Beam {
    ids: Vec<usize>,
    score: f64,
    own: Vec<Memory>,
}

impl G2p {
    /// The sounds of a word of `a` to `z` and `'`; none for other or too many letters.
    pub(crate) fn phones(&self, word: &[u8]) -> Vec<u8> {
        if word.is_empty() || word.len() > MAX_LETTERS {
            return Vec::new();
        }
        let mut states = Vec::with_capacity(word.len());
        for (i, &c) in word.iter().enumerate() {
            let row = match c {
                b'a'..=b'z' => usize::from(c - b'a') + 1,
                b'\'' => LETTERS - 1,
                _ => return Vec::new(),
            };
            states.push(add(self.letters.row(row), self.letter_places.row(i)));
        }
        for layer in &self.encoder {
            states = layer.encode(&states, self.heads);
        }
        let encoded: Vec<_> = states.iter().map(|v| self.encoder_norm.apply(v)).collect();
        let letters: Vec<Memory> = self
            .decoder
            .iter()
            .filter_map(|layer| layer.cross.as_ref())
            .map(|(_, cross)| encoded.iter().map(|v| cross.remember(v)).collect())
            .collect();
        let ids = self.search(&letters);
        ids.into_iter().map(|id| base_phone(id - 3)).collect()
    }

    fn search(&self, letters: &[Memory]) -> Vec<usize> {
        let mut beams = vec![Beam {
            ids: Vec::new(),
            score: 0.0,
            own: vec![Memory::new(); self.decoder.len()],
        }];
        let mut best: Option<(Vec<usize>, f64)> = None;
        for step in 0..PLACES - 2 {
            let mut grown: Vec<(usize, usize, f64)> = Vec::new();
            for (at, beam) in beams.iter_mut().enumerate() {
                let last = beam.ids.last().copied().unwrap_or(START);
                let mut x = add(self.phones.row(last), self.phone_places.row(step));
                for ((layer, own), letters) in self.decoder.iter().zip(&mut beam.own).zip(letters) {
                    x = layer.decode(&x, self.heads, own, letters);
                }
                let scores = self.out.apply(&self.decoder_norm.apply(&x));
                let top = f64::from(scores.iter().copied().fold(f32::NEG_INFINITY, f32::max));
                let sum: f64 = scores.iter().map(|&s| (f64::from(s) - top).exp()).sum();
                let total = top + sum.ln();
                // A reading has at least one sound.
                let first = if step == 0 { END + 1 } else { END };
                for (id, &value) in scores.iter().enumerate().skip(first) {
                    grown.push((at, id, beam.score + f64::from(value) - total));
                }
            }
            grown.sort_by(|a, b| b.2.total_cmp(&a.2));
            let mut next = Vec::new();
            for (at, id, score) in grown.into_iter().take(BEAM) {
                if best.as_ref().is_some_and(|(_, found)| score <= *found) {
                    break;
                }
                let mut ids = beams[at].ids.clone();
                if id == END {
                    best = Some((ids, score));
                } else {
                    ids.push(id);
                    next.push(Beam {
                        ids,
                        score,
                        own: beams[at].own.clone(),
                    });
                }
            }
            beams = next;
            if beams.is_empty() {
                break;
            }
        }
        best.map(|(ids, _)| ids)
            .or_else(|| beams.into_iter().next().map(|beam| beam.ids))
            .unwrap_or_default()
    }
}

/// A model without layers, to stand in for the file.
#[cfg(test)]
pub(crate) fn tiny_file() -> Vec<u8> {
    let head = br#"{"d":8,"heads":1,"ff":8,"enc":0,"dec":0}"#;
    let mut out = u32::try_from(head.len())
        .expect("head length")
        .to_le_bytes()
        .to_vec();
    out.extend_from_slice(head);
    // One scale and one row of 8 for each row, two norms, and the last layer with its bias.
    let body = (LETTERS + PLACES + OUTPUTS + PLACES) * 12 + 2 * 64 + OUTPUTS * 16;
    out.resize(out.len() + body, 0);
    out
}
