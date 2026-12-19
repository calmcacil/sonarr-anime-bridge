use super::{Snapshot, check_stop};
use anyhow::{Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

const MAX_DECODED: usize = 250 << 20;
const MAX_DEPTH: usize = 10_000;

pub(super) fn parse(
    reader: impl Read,
    stop: &CancellationToken,
    skipped: &mut usize,
) -> Result<Snapshot> {
    let start = Instant::now();
    let mut decoded = zstd::stream::read::Decoder::new(reader)?;
    decoded.window_log_max(28)?;
    let mut json = Json {
        input: BufReader::with_capacity(
            32 * 1024,
            DecodedLimit {
                reader: decoded,
                remaining: MAX_DECODED,
            },
        ),
        scratch: Vec::new(),
        stack: Vec::new(),
    };
    json.whitespace()?;
    json.expect(b'{')?;
    let mut mappings = Snapshot::default();
    let mut invalid = HashMap::new();
    json.object(|json, key| {
        check_stop(stop)?;
        let (is_mal, id) = if let Some(rest) = key.strip_prefix("mal:") {
            (true, rest)
        } else if let Some(rest) = key.strip_prefix("anilist:") {
            (false, rest)
        } else if key == "$meta" {
            return dataset_meta(json);
        } else {
            return json.skip(0);
        };
        let Some(id) = positive(id) else {
            *skipped += 1;
            return json.skip(0);
        };
        let map = if is_mal {
            &mut mappings.mal
        } else {
            &mut mappings.anilist
        };
        match source(json)? {
            Ok(Some(tvdb)) => {
                invalid.remove(&(is_mal, id));
                map.insert(id, tvdb);
            }
            Ok(None) => {
                invalid.remove(&(is_mal, id));
                map.remove(&id);
            }
            Err(reason) => {
                invalid.insert((is_mal, id), reason);
                map.remove(&id);
            }
        }
        Ok(())
    })?;
    if let Some(((is_mal, id), reason)) = invalid.into_iter().min_by_key(|(key, _)| *key) {
        bail!(
            "invalid mapping for {}:{id}: {reason}",
            if is_mal { "mal" } else { "anilist" }
        );
    }
    crate::event!("DEBUG", "parsed mapping", "resolver", "mapping_parse", "succeeded",
        "stage" => "parse", "mal_entries" => mappings.mal.len(), "anilist_entries" => mappings.anilist.len(),
        "duration_ms" => start.elapsed().as_millis() as u64);
    Ok(mappings)
}

struct DecodedLimit<R> {
    reader: R,
    remaining: usize,
}

impl<R: Read> Read for DecodedLimit<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Err(io::Error::other("decoded mapping exceeds 250 MiB"));
        }
        let room = self.remaining.min(output.len());
        let n = self.reader.read(&mut output[..room])?;
        self.remaining -= n;
        Ok(n)
    }
}

fn positive(raw: &str) -> Option<i64> {
    raw.parse::<i64>().ok().filter(|&n| n > 0)
}

type Checked<T> = std::result::Result<T, &'static str>;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank(bool, u128, std::cmp::Reverse<i64>);

fn source(json: &mut Json<impl BufRead>) -> Result<Checked<Option<i64>>> {
    if !json.consume(b'{')? {
        return if json.consume(b'n')? {
            json.literal(b"ull")?;
            Ok(Ok(None))
        } else {
            json.skip(0)?;
            Ok(Err("expected source object or null"))
        };
    }
    let mut candidates = HashMap::new();
    json.object(|json, descriptor| {
        let Some((id, scope)) = descriptor
            .strip_prefix("tvdb_show:")
            .and_then(|v| v.split_once(':'))
        else {
            return json.skip(1);
        };
        let Some(id) = positive(id) else {
            return json.skip(1);
        };
        let rank = target(json)?.map(|count| Rank(scope == "s1", count, std::cmp::Reverse(id)));
        candidates.insert(descriptor, rank);
        Ok(())
    })?;
    let mut best = None;
    for rank in candidates.into_values() {
        match rank {
            Ok(rank) => best = best.max(Some(rank)),
            Err(reason) => return Ok(Err(reason)),
        }
    }
    Ok(Ok(best.map(|Rank(_, _, std::cmp::Reverse(id))| id)))
}

fn target(json: &mut Json<impl BufRead>) -> Result<Checked<u128>> {
    if !json.consume(b'{')? {
        return if json.consume(b'n')? {
            json.literal(b"ull")?;
            Ok(Ok(0))
        } else {
            json.skip(1)?;
            Ok(Err("expected episode object or null"))
        };
    }
    let mut ranges = HashSet::new();
    let mut count = Ok(0);
    json.object(|json, key| {
        match json.peek()? {
            b'"' => json.string(false)?,
            b'n' => json.literal(b"null")?,
            _ => {
                json.skip(2)?;
                count = Err("expected string or null episode destination");
            }
        }
        if let Ok(total) = count
            && !ranges.contains(&key)
        {
            count = episodes(&key).map(|n| total + n);
            ranges.insert(key);
        }
        Ok(())
    })?;
    Ok(count)
}

fn episodes(key: &str) -> Checked<u128> {
    let (start, end) = key.split_once('-').unwrap_or((key, ""));
    let start = positive(start).ok_or("invalid episode range")?;
    if end.is_empty() {
        return Ok(1);
    }
    let end = positive(end)
        .filter(|&n| n >= start)
        .ok_or("invalid episode range")?;
    Ok((end - start + 1) as u128)
}

fn dataset_meta(json: &mut Json<impl BufRead>) -> Result<()> {
    let (mut schema, mut generated) = (String::new(), String::new());
    let mut invalid = false;
    if json.consume(b'n')? {
        json.literal(b"ull")?;
    } else if json.consume(b'{')? {
        json.object(|json, key| {
            let dst = if key.eq_ignore_ascii_case("schema_version") {
                &mut schema
            } else if key.eq_ignore_ascii_case("generated_on") {
                &mut generated
            } else {
                return json.skip(1);
            };
            match json.peek()? {
                b'n' => json.literal(b"null")?,
                b'"' => *dst = json.text()?,
                _ => {
                    invalid = true;
                    json.skip(1)?;
                }
            }
            Ok(())
        })?;
    } else {
        json.skip(0)?;
        invalid = true;
    }
    if invalid {
        crate::event!("WARN", "mapping dataset metadata unavailable", "resolver", "mapping_parse", "degraded",
            "stage" => "parse", "reason" => "invalid_dataset_metadata");
    } else {
        crate::event!("DEBUG", "mapping dataset metadata", "resolver", "mapping_parse", "succeeded",
            "stage" => "parse", "schema_version" => schema, "generated_on" => generated);
    }
    Ok(())
}

// Only inspected strings are retained. The skip stack validates arbitrary JSON
// without recursion, converting numbers, or materializing ignored values.
struct Json<R> {
    input: R,
    scratch: Vec<u8>,
    stack: Vec<Frame>,
}

#[derive(Clone, Copy)]
enum Frame {
    Array,
    Object,
}

impl<R: BufRead> Json<R> {
    fn peek(&mut self) -> Result<u8> {
        Ok(self.input.fill_buf()?.first().copied().unwrap_or(0))
    }

    fn take(&mut self) -> Result<u8> {
        let byte = self.peek()?;
        ensure!(byte != 0, "unexpected end or NUL in mapping JSON");
        self.input.consume(1);
        Ok(byte)
    }

    fn consume(&mut self, want: u8) -> Result<bool> {
        if self.peek()? != want {
            return Ok(false);
        }
        self.input.consume(1);
        Ok(true)
    }

    fn expect(&mut self, want: u8) -> Result<()> {
        ensure!(
            self.consume(want)?,
            "expected '{}' in mapping JSON",
            char::from(want)
        );
        Ok(())
    }

    fn whitespace(&mut self) -> Result<()> {
        while matches!(self.peek()?, b' ' | b'\t' | b'\r' | b'\n') {
            self.input.consume(1);
        }
        Ok(())
    }

    fn literal(&mut self, rest: &[u8]) -> Result<()> {
        for &byte in rest {
            self.expect(byte)?;
        }
        Ok(())
    }

    fn object(&mut self, mut entry: impl FnMut(&mut Self, String) -> Result<()>) -> Result<()> {
        self.whitespace()?;
        if self.consume(b'}')? {
            return Ok(());
        }
        loop {
            let key = self.text()?;
            self.colon()?;
            entry(self, key)?;
            self.whitespace()?;
            if self.consume(b'}')? {
                return Ok(());
            }
            self.expect(b',')?;
            self.whitespace()?;
        }
    }

    fn colon(&mut self) -> Result<()> {
        self.whitespace()?;
        self.expect(b':')?;
        self.whitespace()
    }

    fn text(&mut self) -> Result<String> {
        self.scratch.clear();
        self.string(true)?;
        Ok(String::from_utf8_lossy(&self.scratch).into_owned())
    }

    fn string(&mut self, retain: bool) -> Result<()> {
        self.expect(b'"')?;
        let mut high = None;
        loop {
            let byte = self.take()?;
            let byte = match byte {
                b'\\' => match self.take()? {
                    c @ (b'"' | b'\\' | b'/') => c,
                    b'b' => b'\x08',
                    b'f' => b'\x0c',
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'u' => {
                        let digit = self.hex_escape()?;
                        if retain {
                            self.push_escape(digit, &mut high);
                        }
                        continue;
                    }
                    _ => bail!("invalid mapping JSON string escape"),
                },
                b'"' => {
                    if high.is_some() {
                        self.push_char(char::REPLACEMENT_CHARACTER);
                    }
                    return Ok(());
                }
                0..=31 => bail!("unescaped control character in mapping JSON string"),
                c => c,
            };
            if retain {
                if high.take().is_some() {
                    self.push_char(char::REPLACEMENT_CHARACTER);
                }
                self.scratch.push(byte);
            }
        }
    }

    fn hex_escape(&mut self) -> Result<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let digit = char::from(self.take()?)
                .to_digit(16)
                .ok_or_else(|| anyhow::anyhow!("invalid mapping JSON Unicode escape"))?;
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn push_escape(&mut self, digit: u32, high: &mut Option<u32>) {
        if let Some(first) = high.take() {
            if (0xdc00..=0xdfff).contains(&digit) {
                let combined = 0x10000 + ((first - 0xd800) << 10) + digit - 0xdc00;
                self.push_char(char::from_u32(combined).expect("valid surrogate pair"));
                return;
            }
            self.push_char(char::REPLACEMENT_CHARACTER);
        }
        if (0xd800..=0xdbff).contains(&digit) {
            *high = Some(digit);
        } else {
            self.push_char(char::from_u32(digit).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
    }

    fn push_char(&mut self, value: char) {
        self.scratch
            .extend_from_slice(value.encode_utf8(&mut [0; 4]).as_bytes());
    }

    fn skip(&mut self, enclosing_depth: usize) -> Result<()> {
        loop {
            let frame = match self.peek()? {
                b'{' => Some((Frame::Object, b'}')),
                b'[' => Some((Frame::Array, b']')),
                b'"' => {
                    self.string(false)?;
                    None
                }
                b'n' => {
                    self.literal(b"null")?;
                    None
                }
                b't' => {
                    self.literal(b"true")?;
                    None
                }
                b'f' => {
                    self.literal(b"false")?;
                    None
                }
                b'-' | b'0'..=b'9' => {
                    self.number()?;
                    None
                }
                _ => bail!("invalid value in mapping JSON"),
            };
            if let Some((frame, close)) = frame {
                ensure!(
                    enclosing_depth + self.stack.len() < MAX_DEPTH,
                    "mapping JSON exceeds nesting limit"
                );
                self.input.consume(1);
                self.whitespace()?;
                if !self.consume(close)? {
                    if matches!(frame, Frame::Object) {
                        self.string(false)?;
                        self.colon()?;
                    }
                    self.stack.push(frame);
                    continue;
                }
            }
            while let Some(frame) = self.stack.last().copied() {
                self.whitespace()?;
                let close = match frame {
                    Frame::Object => b'}',
                    Frame::Array => b']',
                };
                if self.consume(close)? {
                    self.stack.pop();
                } else {
                    self.expect(b',')?;
                    self.whitespace()?;
                    if matches!(frame, Frame::Object) {
                        self.string(false)?;
                        self.colon()?;
                    }
                    break;
                }
            }
            if self.stack.is_empty() {
                return Ok(());
            }
        }
    }

    fn digits(&mut self) -> Result<()> {
        ensure!(self.peek()?.is_ascii_digit(), "invalid mapping JSON number");
        while self.peek()?.is_ascii_digit() {
            self.input.consume(1);
        }
        Ok(())
    }

    fn number(&mut self) -> Result<()> {
        self.consume(b'-')?;
        if !self.consume(b'0')? {
            self.digits()?;
        }
        if self.consume(b'.')? {
            self.digits()?;
        }
        if matches!(self.peek()?, b'e' | b'E') {
            self.input.consume(1);
            if matches!(self.peek()?, b'+' | b'-') {
                self.input.consume(1);
            }
            self.digits()?;
        }
        Ok(())
    }
}
