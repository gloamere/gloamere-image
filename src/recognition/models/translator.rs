//! Small SentencePiece unigram tokenizer for the two pinned Marian models.
use super::{Component, Result, directory, failed, invalid, session, verified};
use ort::{session::Session, value::Tensor};
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

const VOCAB: usize = 65001;
const PAD: i64 = 65000;
#[derive(serde::Deserialize)]
struct Tokenizer {
    model: Vocabulary,
}
#[derive(serde::Deserialize)]
struct Vocabulary {
    vocab: Vec<(String, f32)>,
}
struct Tokens<'a> {
    symbol: HashMap<&'a str, (i64, f32)>,
    width: usize,
}
impl<'a> Tokens<'a> {
    fn new(words: &'a [(String, f32)]) -> Self {
        let mut symbol = HashMap::new();
        let mut width = 1;
        for (index, (word, cost)) in words.iter().enumerate().skip(2) {
            if word.starts_with('<') && word.ends_with('>')
                || word.starts_with(">>") && word.ends_with("<<")
            {
                continue;
            }
            symbol.insert(word.as_str(), (index as i64, *cost));
            width = width.max(word.chars().count());
        }
        Self { symbol, width }
    }
    fn encode(&self, text: &str, to_zh: bool) -> Vec<i64> {
        let normalized = text.nfkc().collect::<String>();
        let mut ids = vec![];
        if to_zh {
            ids.push(5);
        } // >>cmn_Hans<<
        for word in normalized.split_whitespace() {
            let word = format!("▁{word}");
            let ends: Vec<_> = word
                .char_indices()
                .map(|(i, _)| i)
                .chain([word.len()])
                .collect();
            let mut best = vec![(f32::NEG_INFINITY, 0, 1); ends.len()];
            best[0].0 = 0.;
            for i in 0..ends.len() - 1 {
                for j in i + 1..=(i + self.width).min(ends.len() - 1) {
                    let Some((id, cost)) = self
                        .symbol
                        .get(&word[ends[i]..ends[j]])
                        .copied()
                        .or_else(|| (j == i + 1).then_some((1, -130.)))
                    else {
                        continue;
                    };
                    let score = best[i].0 + cost;
                    if score > best[j].0 {
                        best[j] = (score, i, id);
                    }
                }
            }
            let mut cursor = ends.len() - 1;
            let start = ids.len();
            while cursor > 0 {
                let (_, prev, id) = best[cursor];
                ids.push(id);
                cursor = prev;
            }
            ids[start..].reverse();
        }
        ids.push(0);
        ids
    }
}
fn sentence(
    enc: &mut Session,
    dec: &mut Session,
    ids: Vec<i64>,
    words: &[(String, f32)],
) -> Result<String> {
    let len = ids.len();
    if len > 256 {
        return Err(invalid("单行内容太长，请在句号处分行"));
    }
    let shape = [1usize, len];
    let input = Tensor::from_array((shape, ids.into_boxed_slice())).map_err(failed)?;
    let mask = Tensor::from_array((shape, vec![1i64; len].into_boxed_slice())).map_err(failed)?;
    let encoded = enc
        .run(ort::inputs!["input_ids"=>input,"attention_mask"=>&mask])
        .map_err(failed)?;
    let (_, hidden) = encoded[0].try_extract_tensor::<f32>().map_err(failed)?;
    if hidden.len() != len * 512 {
        return Err(invalid("翻译编码长度不符"));
    }
    let mut beams = vec![(0f32, vec![PAD])];
    let mut complete = None::<(f32, Vec<i64>)>;
    let mut finished = 0;
    const WIDTH: usize = 4;
    for step in 1..=(len * 3 + 16).min(144) {
        let n = beams.len();
        if n == 0 {
            break;
        }
        let input = Tensor::from_array((
            [n, step],
            beams
                .iter()
                .flat_map(|(_, seq)| seq.iter().copied())
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ))
        .map_err(failed)?;
        let mask = Tensor::from_array(([n, len], vec![1i64; n * len].into_boxed_slice()))
            .map_err(failed)?;
        let context = Tensor::from_array(([n, len, 512], hidden.repeat(n).into_boxed_slice()))
            .map_err(failed)?;
        let result=dec.run(ort::inputs!["input_ids"=>input,"encoder_attention_mask"=>mask,"encoder_hidden_states"=>context]).map_err(failed)?;
        let (_, logits) = result[0].try_extract_tensor::<f32>().map_err(failed)?;
        if logits.len() != n * step * VOCAB {
            return Err(invalid("翻译模型输出格式不符"));
        }
        let mut candidates = Vec::with_capacity(n * WIDTH);
        for ((score, seq), chunk) in beams.iter().zip(logits.chunks_exact(step * VOCAB)) {
            let scores = &chunk[chunk.len() - VOCAB..chunk.len() - 1];
            for (id, logprob) in best::<WIDTH>(scores) {
                if !logprob.is_finite() {
                    continue;
                }
                let next = score + logprob;
                if id == 0 {
                    if seq.len() > 1 {
                        let normalized = next / step as f32;
                        if complete.as_ref().is_none_or(|(s, _)| *s < normalized) {
                            complete = Some((normalized, seq.clone()));
                        }
                        finished += 1;
                    }
                } else if !seq.ends_with(&[id; 4]) {
                    let mut path = seq.clone();
                    path.push(id);
                    candidates.push((next, path));
                }
            }
        }
        candidates.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        candidates.truncate(WIDTH);
        if finished >= WIDTH
            && let Some((s, _)) = &complete
            && candidates
                .first()
                .is_none_or(|(v, _)| v / (step as f32 + 1.) <= *s)
        {
            break;
        }
        beams = candidates;
    }
    let (_, sequence) = complete.ok_or_else(|| invalid("译文过长或重复，请将长句拆开再试"))?;
    let text = sequence
        .iter()
        .skip(1)
        .map(|&i| words[i as usize].0.as_str())
        .collect::<String>();
    let text = text.replace('▁', " ").trim().to_owned();
    if text.is_empty() {
        Err(invalid("未产生译文，请检查语言方向"))
    } else {
        Ok(text)
    }
}

/// Scores from different hypotheses are comparable only after log-softmax.
fn best<const N: usize>(scores: &[f32]) -> [(i64, f32); N] {
    let mut top = [(0, f32::NEG_INFINITY); N];
    for (i, &value) in scores.iter().enumerate() {
        if !value.is_finite() || value <= top[N - 1].1 {
            continue;
        }
        let mut j = N - 1;
        while j > 0 && top[j - 1].1 < value {
            top[j] = top[j - 1];
            j -= 1;
        }
        top[j] = (i as i64, value);
    }
    let max = top[0].1;
    let norm = scores
        .iter()
        .filter(|v| v.is_finite())
        .map(|v| (v - max).exp())
        .sum::<f32>()
        .ln();
    top.map(|(id, v)| (id, v - max - norm))
}
pub(super) fn translate(component: Component, lines: Vec<String>) -> Result<Vec<String>> {
    let names = component.names();
    let words = serde_json::from_slice::<Tokenizer>(&verified(&directory()?, &names[2])?)
        .map_err(failed)?
        .model
        .vocab;
    let to_zh = component == Component::ToChinese;
    if words.len() != VOCAB
        || words[PAD as usize].0 != "<pad>"
        || to_zh && words[5].0 != ">>cmn_Hans<<"
    {
        return Err(invalid("请检查词典与模型版本"));
    }
    let tokens = Tokens::new(&words);
    let mut enc = session(&names[0])?;
    let mut dec = session(&names[1])?;
    lines
        .into_iter()
        .map(|s| {
            if !s.chars().any(char::is_alphabetic) {
                return Ok(s);
            }
            sentence(&mut enc, &mut dec, tokens.encode(&s, to_zh), &words)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scores_compare_across_beams() {
        let a = best::<2>(&[1., 2., 1., 0.]);
        let b = best::<2>(&[1001., 1002., 1001., 1000.]);
        assert_eq!(a, b);
        assert_eq!(a[0].0, 1);
        assert!(a[0].1 < 0. && a[0].1 > a[1].1);
    }
    #[test]
    fn longest_word_is_not_always_the_best_path() {
        let words = ["</s>", "<unk>", "▁", "▁图片", "图", "片", "▁图", "▁A"]
            .map(|s| (s.to_owned(), if s == "▁图片" { -10. } else { -1. }));
        let tokens = Tokens::new(&words);
        assert_eq!(tokens.encode("图片  Ａ", false), [6, 5, 7, 0]);
        assert_eq!(tokens.encode("Ａ中", true), [5, 7, 1, 0]);
    }
}
