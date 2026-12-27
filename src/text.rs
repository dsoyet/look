use super::*;
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use std::sync::LazyLock;
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};
static SYNTAX: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
pub fn supported(e: &str) -> bool {
    matches!(
        e,
        "txt"
            | "srt"
            | "ass"
            | "ssa"
            | "vtt"
            | "lrc"
            | "nfo"
            | "config"
            | "properties"
            | "cnf"
            | "log"
            | "jsonl"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "ts"
            | "tsx"
            | "jsx"
            | "ps1"
            | "go"
            | "kt"
            | "vue"
            | "sql"
            | "xml"
            | "json"
            | "rs"
            | "py"
            | "js"
            | "c"
            | "h"
            | "cpp"
            | "cs"
            | "java"
            | "sh"
            | "bat"
            | "css"
            | "html"
            | "rtf"
            | "conf"
            | "env"
    ) || SYNTAX.find_syntax_by_extension(e).is_some()
}
pub struct Code(Option<HighlightLines<'static>>, bool);
impl Code {
    pub fn new(e: &str) -> Self {
        let token = match e {
            "jsonl" => "json",
            "yml" => "yaml",
            "tsx" | "ts" | "jsx" => "js",
            "toml" | "cfg" | "ini" => return Self(None, true),
            "txt" | "log" | "" => return Self(None, false),
            _ => e,
        };
        Self(
            SYNTAX
                .find_syntax_by_token(token)
                .map(|s| HighlightLines::new(s, &THEMES.themes["base16-ocean.dark"])),
            false,
        )
    }
    pub fn line(&mut self, line: &str) -> Vec<Span> {
        if self.1 {
            let line = line.trim_end_matches(['\n', '\r']);
            let span = |s: &str, c| Span {
                mono: true,
                ..Span::new(s, c)
            };
            if line.trim_start().starts_with(['#', ';']) {
                return vec![span(line, 0x8996a9)];
            }
            if line.trim_start().starts_with('[') {
                return vec![span(line, BLUE)];
            }
            if let Some((key, value)) = line.split_once('=') {
                return vec![span(key, BLUE), span("=", INK), span(value, 0xa3be8c)];
            }
        }
        if line.len() < 8192
            && let Some(h) = &mut self.0
            && let Ok(runs) = h.highlight_line(line, &SYNTAX)
        {
            return runs
                .into_iter()
                .map(|(style, s)| {
                    let c = style.foreground;
                    Span {
                        mono: true,
                        ..Span::new(
                            s.trim_end_matches(['\n', '\r']),
                            u32::from_be_bytes([0, c.r, c.g, c.b]),
                        )
                    }
                })
                .collect();
        }
        vec![Span {
            mono: true,
            ..Span::new(line.trim_end_matches(['\n', '\r']), INK)
        }]
    }
}
pub fn encoding(sample: &[u8]) -> Result<&'static Encoding> {
    if let Some((enc, _)) = Encoding::for_bom(sample) {
        return Ok(enc);
    }
    ensure!(!sample.contains(&0), "Binary file");
    if std::str::from_utf8(sample)
        .err()
        .is_none_or(|e| e.error_len().is_none())
    {
        return Ok(UTF_8);
    }
    let mut det = chardetng::EncodingDetector::new();
    det.feed(sample, true);
    Ok(det.guess(None, true))
}
pub fn decode(b: &[u8]) -> Result<String> {
    Ok(encoding(b)?.decode(b).0.into_owned())
}
pub struct Source<R> {
    r: BufReader<R>,
    enc: &'static Encoding,
    e: String,
    offsets: Vec<u64>,
    length: u64,
    end: Option<usize>,
    cache: std::collections::BTreeMap<usize, Vec<Span>>,
    tail: Option<(usize, Code)>,
}
const BLOCK: usize = 256;
impl<R: Read + Seek> Source<R> {
    pub fn new(mut r: R, e: &str) -> Result<Self> {
        let length = r.seek(SeekFrom::End(0))?;
        r.rewind()?;
        let mut r = BufReader::with_capacity(65536, r);
        let enc = encoding(r.fill_buf()?)?;
        Ok(Self {
            r,
            enc,
            e: e.into(),
            offsets: vec![0],
            length,
            end: None,
            cache: Default::default(),
            tail: None,
        })
    }
    fn chunk(&mut self, b: &mut Vec<u8>) -> Result<bool> {
        b.clear();
        // Bound memory even on malformed logs without line breaks.
        if self.enc == UTF_16LE || self.enc == UTF_16BE {
            let nl = if self.enc == UTF_16LE {
                [10, 0]
            } else {
                [0, 10]
            };
            let mut u = [0; 2];
            while b.len() < 65536 && self.r.read_exact(&mut u).is_ok() {
                b.extend(u);
                if u == nl {
                    break;
                }
            }
        } else {
            self.r.by_ref().take(65536).read_until(b'\n', b)?;
        }
        Ok(!b.is_empty())
    }
    // A bounded chunk is not a logical line. Keep only the horizontal
    // window for shaping, but advance the sparse index to the next newline.
    fn line(&mut self, b: &mut Vec<u8>, skip: usize) -> Result<Option<usize>> {
        let newline: &[u8] = if self.enc == UTF_16LE {
            &[10, 0]
        } else if self.enc == UTF_16BE {
            &[0, 10]
        } else {
            &[10]
        };
        if !self.chunk(b)? {
            return Ok(None);
        }
        let mut skipped = 0;
        if b.len() == 65536 && !b.ends_with(newline) {
            let mut rest = Vec::new();
            while self.chunk(&mut rest)? {
                let more = rest.len() == 65536 && !rest.ends_with(newline);
                if skip > skipped {
                    let count = self
                        .enc
                        .decode(b)
                        .0
                        .chars()
                        .map(|c| if c == '\t' { 4 } else { 1 })
                        .sum::<usize>();
                    if skipped + count <= skip {
                        skipped += count;
                        std::mem::swap(b, &mut rest);
                    } else if b.len() == 65536 {
                        b.extend_from_slice(&rest);
                    }
                }
                if !more {
                    break;
                }
                if newline.len() == 1 && (skip <= skipped || b.len() > 65536) {
                    self.r.skip_until(b'\n')?;
                    break;
                }
            }
        }
        Ok(Some(skipped))
    }
    pub fn scene(&mut self, v: View, j: &Job) -> Result<Scene> {
        let size = 17. * v.z;
        let h = 24. * v.z as f64;
        let first = (v.y / h) as usize;
        let count = (v.h as f64 / h).ceil() as usize + 2;
        let block = (first / BLOCK).min(self.offsets.len() - 1);
        let mut i = block * BLOCK;
        self.r.seek(SeekFrom::Start(self.offsets[block]))?;
        let mut b = vec![];
        let mut s = Scene::default();
        // Cache a bounded scrollback of highlighted lines in both directions.
        self.cache.retain(|i, _| i.abs_diff(first) < 512);
        let hit = self.cache.range(first..first + count).count() == count;
        let reuse = self.cache.contains_key(&first)
            && self
                .tail
                .as_ref()
                .is_some_and(|(n, _)| *n >= first && *n <= first + count);
        let (resume, mut code) = if hit {
            (first + count, Code(None, false))
        } else if reuse {
            self.tail.take().unwrap()
        } else {
            (0, Code::new(&self.e))
        };

        while i < first + count {
            if i.is_multiple_of(BLOCK) && (j.stopped() || j.view.lock().unwrap().y != v.y) {
                break;
            }
            let advance = size * 0.6;
            let skip = ((v.x / advance) as usize).saturating_sub(8);
            let Some(skipped) = self.line(&mut b, skip)? else {
                self.end = Some(i);
                break;
            };
            if i >= first || (i >= resume && i >= first.saturating_sub(32) && code.0.is_some()) {
                let mut line = self.enc.decode(&b).0.replace('\t', "    ");
                // Bound shaping cost on megabyte lines, including horizontal scroll.
                let mut x = 16. - v.x;
                if j.thumbnail || line.len() > 4096 || skipped != 0 {
                    let relative = skip - skipped;
                    let limit = (v.w / advance).ceil() as usize + 32;
                    line = line.chars().skip(relative).take(limit).collect();
                    x += skip as f32 * advance;
                }
                let spans = if skipped == 0
                    && i < resume
                    && b.len() < 1024
                    && let Some(cached) = self.cache.get(&i)
                {
                    cached.clone()
                } else {
                    let spans = code.line(&line);
                    if b.len() < 1024 && skipped == 0 && !hit {
                        self.cache.insert(i, spans.clone());
                    }
                    spans
                };
                if i >= first {
                    s.label(
                        [x, (i as f64 * h - v.y) as _, (v.w - x).max(1.), h as f32],
                        size,
                        spans,
                    );
                }
            }
            i += 1;
            if i == self.offsets.len() * BLOCK {
                self.offsets.push(self.r.stream_position()?)
            }
        }
        if !hit {
            self.tail = Some((i, code));
        }
        s.height = self.end.unwrap_or(self.length.min(1 << 45) as usize + 1) as f64 * h;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_rows_are_not_split_at_chunk_boundaries() -> Result<()> {
        let mut bytes = vec![b'a'; 65536];
        bytes.extend_from_slice(b"tail\nnext");
        let mut text = Source::new(Cursor::new(bytes), "log")?;
        let mut b = vec![];
        assert_eq!(text.line(&mut b, 65536)?, Some(65536));
        assert_eq!(b, b"tail\n");
        assert_eq!(text.line(&mut b, 0)?, Some(0));
        assert_eq!(b, b"next");
        assert_eq!(text.line(&mut b, 0)?, None);
        Ok(())
    }
    #[test]
    fn incomplete_utf8_sample_and_utf16_bom() -> Result<()> {
        assert_eq!(encoding(&[b'a', 0xe4, 0xb8])?, UTF_8);
        assert_eq!(decode(&[0xff, 0xfe, 0x2d, 0x4e])?, "中");
        assert_eq!(decode(&[0xfe, 0xff, 0x4e, 0x2d])?, "中");
        Ok(())
    }
}

pub fn plausible(sample: &[u8]) -> bool {
    let Ok(enc) = encoding(sample) else {
        return false;
    };
    let (decoded, _, errors) = enc.decode(sample);
    let text = if errors && sample.len() == 8192 {
        decoded.trim_end_matches('\u{fffd}')
    } else {
        &decoded
    };
    !text.is_empty()
        && !text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c')) || c == '\u{fffd}'
        })
}

#[cfg(test)]
mod probe_tests {
    use super::*;
    #[test]
    fn headers() {
        for e in ["srt", "ass", "ssa", "vtt", "lrc", "nfo"] {
            assert!(supported(e));
        }
        assert!(plausible("字幕\n".as_bytes()));
        assert!(plausible(b"\xff\xfeA\0\n\0"));
        assert!(plausible(
            &encoding_rs::GB18030.encode("中文测试文本内容\n").0
        ));
        assert!(!plausible(b"\0\x01\x02"));
        assert!(!plausible(b"\x01\x02\x03"));
    }
}
