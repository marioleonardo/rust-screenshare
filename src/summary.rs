//! Il riassunto di una riunione, fatto da un modello che gira su questo computer.

use crate::speech::Model;
use ahash::AHashMap;
use candle_core::quantized::gguf_file::{Content, Value};
use candle_core::{Device, Tensor};
use candle_transformers::models::quantized_qwen3::ModelWeights;
use std::path::{Path, PathBuf};
use tokenizers::models::bpe::BPE;
use tokenizers::pre_tokenizers::byte_level::ByteLevel;
use tokenizers::pre_tokenizers::sequence::Sequence;
use tokenizers::pre_tokenizers::split::{Split, SplitPattern};
use tokenizers::{AddedToken, SplitDelimiterBehavior, Tokenizer};

pub const MODEL: Model = Model {
    name: "Riassunti",
    hint: "Qwen3 1.7B di Alibaba (Apache 2.0). Servono circa 6 GB di memoria liberi",
    from: "Qwen/Qwen3-1.7B-GGUF/resolve/90862c4b9d2787eaed51d12237eafdfe7c5f6077",
    file: "Qwen3-1.7B-Q8_0.gguf",
    megabytes: 1834,
    sha256: "061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a",
    european: false,
};

/// Quanto testo si legge per volta: oltre, il modello si perde.
const CHUNK: usize = 2600;
const ANSWER: usize = 700;
const NOTES: usize = 300;
const WORDS: &str =
    r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+";
const ROLE: &str = "Riassumi riunioni. Usa solo quello che è scritto nella trascrizione, senza inventare. \
    Rispondi nella lingua della trascrizione.";
const SHAPE: &str = "Scrivi in Markdown:\n## Riassunto\ndue o tre frasi\n## Decisioni\nelenco\n## Da fare\n\
    elenco: chi, cosa, entro quando\nSe una parte manca scrivi \"Nessuna\".";

type Result<T> = std::result::Result<T, String>;

struct Brain {
    model: ModelWeights,
    words: Tokenizer,
    end: u32,
}

fn fail(e: impl std::fmt::Display) -> String {
    format!("il riassunto non riesce: {e}")
}

impl Brain {
    fn load(path: &Path) -> Result<Brain> {
        let mut file = std::io::BufReader::new(std::fs::File::open(path).map_err(fail)?);
        let c = Content::read(&mut file).map_err(fail)?;
        let list = |k: &str| match c.metadata.get(k) {
            Some(Value::Array(a)) => Ok(a),
            _ => Err(fail("modello incompleto")),
        };
        let text = |v: &Value| v.to_string().cloned().map_err(fail);
        let names = list("tokenizer.ggml.tokens")?.iter().map(text).collect::<Result<Vec<_>>>()?;
        let pair = |v: &Value| {
            let s = text(v)?;
            let (a, b) = s.split_once(' ').ok_or_else(|| fail("modello incompleto"))?;
            Ok((a.to_string(), b.to_string()))
        };
        let merges = list("tokenizer.ggml.merges")?.iter().map(pair).collect::<Result<Vec<_>>>()?;
        let vocab: AHashMap<String, u32> = names.iter().cloned().zip(0..).collect();
        let mut words = Tokenizer::new(BPE::builder().vocab_and_merges(vocab, merges).build().map_err(fail)?);
        let split = Split::new(SplitPattern::Regex(WORDS.into()), SplitDelimiterBehavior::Isolated, false);
        let bytes = ByteLevel::new(false, false, false);
        words.with_pre_tokenizer(Some(Sequence::new(vec![split.map_err(fail)?.into(), bytes.into()])));
        words.with_decoder(Some(ByteLevel::default()));
        // 3 e 4: i segni che non sono parole, come fine del messaggio.
        let kinds = list("tokenizer.ggml.token_type")?;
        let special = names.iter().zip(kinds).filter(|(_, k)| matches!(k.to_i32(), Ok(3 | 4)));
        let special: Vec<_> = special.map(|(n, _)| AddedToken::from(n.clone(), true)).collect();
        words.add_special_tokens(&special);
        let end = words.token_to_id("<|im_end|>").ok_or_else(|| fail("modello incompleto"))?;
        let model = ModelWeights::from_gguf(c, &mut file, &Device::Cpu).map_err(fail)?;
        Ok(Brain { model, words, end })
    }

    fn count(&self, text: &str) -> usize {
        self.words.encode(text, false).map_or(text.len(), |e| e.len())
    }

    /// `step` riceve quanto manca, da 0 a 1, e risponde falso per smettere.
    fn ask(&mut self, question: &str, most: usize, step: &dyn Fn(f32) -> bool) -> Result<String> {
        // Chi parla in riunione non deve poter chiudere la domanda e scriverne un'altra.
        let question = question.replace("<|", "< |");
        let all = format!(
            "<|im_start|>system\n{ROLE}<|im_end|>\n<|im_start|>user\n{question} /no_think<|im_end|>\n\
             <|im_start|>assistant\n<think>\n\n</think>\n\n"
        );
        let ids = self.words.encode(all, false).map_err(fail)?.get_ids().to_vec();
        let work = (ids.len() + most * 3) as f32;
        self.model.clear_kv_cache();
        let mut at = 0;
        let mut read = |ids: &[u32]| {
            let t = Tensor::new(ids, &Device::Cpu)?.unsqueeze(0)?;
            at += ids.len();
            self.model.forward(&t, at - ids.len())?.squeeze(0)?.to_vec1::<f32>()
        };
        let mut next = Vec::new();
        for (i, c) in ids.chunks(128).enumerate() {
            if !step((i * 128) as f32 / work) {
                return Err("annullato".into());
            }
            next = read(c).map_err(fail)?;
        }
        let mut out: Vec<u32> = Vec::new();
        while out.len() < most {
            let best = next.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(self.end, |b| b.0 as u32);
            if best == self.end {
                break;
            }
            out.push(best);
            if !step((ids.len() + out.len() * 3) as f32 / work) {
                return Err("annullato".into());
            }
            next = read(&[best]).map_err(fail)?;
        }
        Ok(self.words.decode(&out, true).map_err(fail)?.trim().to_string())
    }
}

/// Divide a righe intere, in pezzi che il modello legge in una volta.
fn pieces(text: &str, most: usize, count: impl Fn(&str) -> usize) -> Vec<String> {
    let mut out = vec![(String::new(), 0)];
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        // Una riga smisurata si spezza: non deve far saltare il resto.
        let letters: Vec<char> = line.chars().collect();
        for part in letters.chunks(most) {
            let part: String = part.iter().collect();
            let n = count(&part) + 1;
            if out.last().is_some_and(|l| l.1 > 0 && l.1 + n > most) {
                out.push((String::new(), 0));
            }
            let last = out.last_mut().unwrap();
            last.0 += &part;
            last.0.push('\n');
            last.1 += n;
        }
    }
    out.into_iter().map(|p| p.0).filter(|p| !p.is_empty()).collect()
}

fn condense(b: &mut Brain, text: &str, step: &dyn Fn(f32) -> bool) -> Result<String> {
    let mut parts = pieces(text, CHUNK, |t| b.count(t));
    let mut from = 0.0;
    // Le riunioni lunghe: prima gli appunti di ogni pezzo, poi il riassunto degli appunti.
    while parts.len() > 1 {
        let share = (1.0 - from) * 0.8 / parts.len() as f32;
        let mut notes = String::new();
        for (i, p) in parts.iter().enumerate() {
            let q = format!(
                "Parte {} di {} di una riunione:\n{p}\n\nScrivi appunti brevi, in elenco: argomenti, decisioni, \
                 cose da fare con chi e quando. Copia i numeri e le date come sono.",
                i + 1,
                parts.len()
            );
            let start = from + share * i as f32;
            notes += &b.ask(&q, NOTES, &|p| step(start + share * p))?;
            notes.push('\n');
        }
        from += share * parts.len() as f32;
        let shorter = pieces(&notes, CHUNK, |t| b.count(t));
        if shorter.len() >= parts.len() {
            return Err(fail("troppo lungo"));
        }
        parts = shorter;
    }
    let text = parts.pop().ok_or("la trascrizione è vuota")?;
    b.ask(&format!("Trascrizione:\n{text}\n\n{SHAPE}"), ANSWER, &|p| step(from + (1.0 - from) * p))
}

/// I numeri di almeno due cifre, senza i punti in mezzo.
fn figures(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let mut out = vec![String::new()];
    for (i, x) in c.iter().enumerate() {
        match x {
            '0'..='9' => out.last_mut().unwrap().push(*x),
            '.' | ',' if i > 0 && digit(i - 1) && digit(i + 1) => {}
            _ => out.push(String::new()),
        }
    }
    out.retain(|n| n.len() > 1);
    out
}

/// Le cifre del riassunto che nella trascrizione non ci sono: il modello a volte le sbaglia.
fn doubtful(transcript: &str, summary: &str) -> Vec<String> {
    // I minuti a inizio riga non sono cose dette.
    let said = |l: &str| l.strip_prefix('[').and_then(|l| l.split_once(']')).map_or(l.to_string(), |l| l.1.into());
    let known = figures(&transcript.lines().map(said).collect::<Vec<_>>().join("\n"));
    let mut out = figures(summary);
    out.retain(|n| !known.contains(n));
    out.sort();
    out.dedup();
    out
}

/// Legge una trascrizione e le mette accanto il riassunto.
pub fn write(transcript: &Path, step: impl Fn(f32) -> bool) -> Result<(PathBuf, String)> {
    let size = std::fs::metadata(transcript).map_err(fail)?.len();
    if size > 4 << 20 {
        return Err("il file è troppo grande per essere una trascrizione".into());
    }
    let text = std::fs::read_to_string(transcript).map_err(|_| "questo file non è testo")?;
    let mut b = Brain::load(&MODEL.path())?;
    let mut out = condense(&mut b, &text, &step)?;
    let odd = doubtful(&text, &out);
    if !odd.is_empty() {
        out += &format!("\n\n**Controlla queste cifre:** nella trascrizione non ci sono così: {}.", odd.join(", "));
    }
    out += "\n\n_Fatto da un modello su questo computer: può sbagliare, ricontrolla._\n";
    let path = transcript.with_extension("riassunto.md");
    std::fs::write(&path, &out).map_err(fail)?;
    Ok((path, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i_pezzi_non_perdono_nulla() {
        let text = "uno due\ntre\n\nquattro cinque sei\nsette\n";
        let p = pieces(text, 7, |t| t.split_whitespace().count());
        assert_eq!(p.concat().split_whitespace().collect::<Vec<_>>(), text.split_whitespace().collect::<Vec<_>>());
        assert!(
            p.len() > 1 && p.iter().all(|p| p.lines().map(|l| l.split_whitespace().count() + 1).sum::<usize>() <= 7)
        );
        assert!(pieces("\n \n", 7, str::len).is_empty());
    }

    #[test]
    fn le_cifre_inventate_si_segnalano() {
        let text = "[00:44] Anna: diecimila euro, anzi 10.000, entro il 20 gennaio\n[01:40] Bruno: 1,5 milioni";
        assert_eq!(doubtful(text, "- 10000 euro, 40000€ e 600€, il 20, alle 01:40, 15"), ["01", "40", "40000", "600"]);
        assert!(doubtful(text, "10.000 euro entro il 20").is_empty());
    }

    /// `PROJ_HOME` con dentro `modelli/Qwen3-1.7B-Q8_0.gguf`, `TESTO` la trascrizione.
    #[test]
    #[ignore = "serve il modello"]
    fn riassume_davvero() {
        let start = std::time::Instant::now();
        let last = std::cell::Cell::new(0.0);
        let step = |p: f32| {
            assert!(p >= last.get() && p <= 1.0, "{p}");
            last.set(p);
            true
        };
        let (path, text) = write(Path::new(&std::env::var("TESTO").unwrap()), step).unwrap();
        println!("{} in {:?}\n{text}", path.display(), start.elapsed());
        assert!(["## Riassunto", "## Decisioni", "## Da fare"].iter().all(|t| text.contains(t)));
    }
}
