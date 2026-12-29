//! Removes the VIN and the serial numbers it can recognise from a recording.
//!
//! Every replacement has the length of what it replaces, so no length field
//! changes and the file still replays; a VIN's check digit and the checksum of
//! raw K-line packets are recalculated. The same number always gets the same
//! replacement, also where it turns up in another module's answer or in a CAN
//! frame.
//!
//! What it finds: VINs in the fields that carry them (UDS `F190`, KWP `1A 90`,
//! OBD-II mode 09), anywhere as text, and spread over CAN frames; and the
//! fields in [`SERIAL_DIDS`] and [`SERIAL_KWP`], with every other copy of their
//! contents. A number stored any other way (packed digits, a maker's own
//! field) is not found, so a person must still look at the result.

use crate::format::{hex, Frame, Line, Record, Recording};
use opentune_core::privacy::is_vin_like;
use opentune_core::redact::{redact, RedactContext, PART};
use std::collections::{BTreeMap, HashMap};

/// UDS identifiers that hold a serial number or name a workshop
/// (ISO 14229-1 Annex C, and Volkswagen's FAZIT string).
pub const SERIAL_DIDS: &[(u16, &str)] = &[
    (0xF15A, "programming fingerprint (tester serial number)"),
    (0xF15B, "programming fingerprint (tester serial number)"),
    (0xF15C, "programming fingerprint (tester serial number)"),
    (0xF17C, "FAZIT production string"),
    (0xF18C, "control unit serial number"),
    (0xF198, "workshop code or tester serial number"),
];

/// The same for KWP2000 `1A` options (ISO 14230-3).
pub const SERIAL_KWP: &[(u8, &str)] = &[
    (0x98, "workshop code or tester serial number"),
    (0x9A, "calibration workshop code or equipment number"),
];

/// The workshop code inside VW's `1A 9B` answer.
const VAG_WORKSHOP: std::ops::Range<usize> = 22..28;

/// One value that was replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// What it is.
    pub what: String,
    /// The original with its middle hidden.
    pub was: String,
    /// What stands there now.
    pub now: String,
    /// In how many records.
    pub records: usize,
}

/// What [`sanitize`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Every replaced value.
    pub changes: Vec<Change>,
    /// What was taken out altogether.
    pub removed: Vec<String>,
    /// Text that looks like a number of its own kind: for a person to judge.
    pub check: Vec<String>,
}

/// The warning that goes with every report.
pub const WARNING: &str = "This cannot promise that everything was found. Numbers can also be \
     packed into bytes, or sit in a maker's own fields. Look through the file before you share \
     it; fault codes, mileage and coding are still in it.";

/// `b` with its middle hidden, readable when it is text.
fn mask(b: &[u8]) -> String {
    let text = b.iter().all(|c| (0x20..0x7F).contains(c));
    let s: Vec<char> = if text {
        b.iter().map(|c| char::from(*c)).collect()
    } else {
        hex::encode(b).chars().collect()
    };
    let keep = (s.len() / 5).min(3);
    let mut out: String = s[..keep].iter().collect();
    out.push('…');
    out.extend(&s[s.len() - keep..]);
    format!("{out} ({} bytes)", b.len())
}

fn shown(b: &[u8]) -> String {
    if b.iter().all(|c| (0x20..0x7F).contains(c)) {
        String::from_utf8_lossy(b).into_owned()
    } else {
        hex::encode(b)
    }
}

/// The replacement for the `n`th VIN. Maker, model and year stay; plant and
/// serial number become `00000n`. The check digit is set again when the
/// original had a valid one.
fn fake_vin(vin: &[u8; 17], n: usize) -> [u8; 17] {
    let mut v = *vin;
    v[10..].copy_from_slice(format!("{:07}", n % 100).as_bytes());
    let valid = |v: &[u8]| {
        opentune_vin::decode_vin(&String::from_utf8_lossy(v))
            .is_ok_and(|d| d.check_digit_valid == Some(true))
    };
    if valid(vin) {
        for c in b"0123456789X" {
            v[8] = *c;
            if valid(&v) {
                break;
            }
        }
    }
    v
}

/// The replacement for the `n`th serial number: digits become `0`, letters
/// `X`, binary bytes `00`, and `n` stands at the end.
fn fake_serial(b: &[u8], n: usize) -> Vec<u8> {
    let text = b.iter().all(|c| (0x20..0x7F).contains(c));
    let mut out: Vec<u8> = b
        .iter()
        .map(|c| match c {
            b'0'..=b'9' if text => b'0',
            b'A'..=b'Z' | b'a'..=b'z' if text => b'X',
            c if text => *c,
            _ => 0,
        })
        .collect();
    if text {
        let mut n = n;
        for c in out.iter_mut().rev().filter(|c| c.is_ascii_alphanumeric()) {
            *c = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
    } else if let Some(l) = out.last_mut() {
        *l = n as u8;
    }
    out
}

/// Text runs in `b`.
fn runs(b: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = None;
    for (i, c) in b.iter().enumerate() {
        match (c.is_ascii_alphanumeric(), from) {
            (true, None) => from = Some(i),
            (false, Some(a)) => {
                out.push((a, i));
                from = None;
            }
            _ => {}
        }
    }
    out.extend(from.map(|a| (a, b.len())));
    out
}

fn as_vin(b: &[u8]) -> Option<[u8; 17]> {
    let v: [u8; 17] = b.try_into().ok()?;
    v.iter().all(u8::is_ascii_alphanumeric).then_some(v)
}

/// The byte positions of an OBD-II mode 09 answer that carry the VIN: on
/// K-line it comes in numbered parts, each repeating `49 02 <n>`.
fn obd_vin(a: &[u8]) -> Option<[usize; 17]> {
    let (mut at, mut i) = (Vec::new(), 0);
    while i < a.len() {
        if matches!(&a[i..], [0x49, 0x02, n, ..] if (1..=5).contains(n)) {
            i += 3;
        } else {
            at.push(i);
            i += 1;
        }
    }
    let at: Vec<usize> = at.into_iter().skip_while(|i| a[*i] == 0).take(17).collect();
    let at: [usize; 17] = at.try_into().ok()?;
    at.iter()
        .all(|i| a[*i].is_ascii_alphanumeric())
        .then_some(at)
}

/// The fields a request's answer holds: name and place. `None` as the name
/// is the VIN.
fn fields(q: &[u8], a: &[u8]) -> Vec<(Option<&'static str>, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    match (q, a) {
        ([0x22, dids @ ..], [0x62, ..]) => {
            // Every requested identifier with its data, up to the next one.
            let mut starts: Vec<(u16, usize)> = Vec::new();
            let mut from = 1;
            for d in dids.chunks_exact(2) {
                if let Some(p) = a[from..].windows(2).position(|w| w == d) {
                    from += p + 2;
                    starts.push((u16::from_be_bytes([d[0], d[1]]), from));
                }
            }
            for (i, (did, at)) in starts.iter().enumerate() {
                let end = starts.get(i + 1).map_or(a.len(), |n| n.1 - 2);
                if *did == 0xF190 {
                    out.push((None, *at..end));
                } else if let Some((_, name)) = SERIAL_DIDS.iter().find(|d| d.0 == *did) {
                    out.push((Some(*name), *at..end));
                }
            }
        }
        ([0x1A, 0x90], [0x5A, 0x90, ..]) => out.push((None, 2..a.len())),
        ([0x1A, 0x9B], [0x5A, 0x9B, ..]) if a.len() >= VAG_WORKSHOP.end => {
            out.push((Some("workshop code"), VAG_WORKSHOP));
        }
        ([0x1A, o], [0x5A, p, ..]) if o == p => {
            if let Some((_, name)) = SERIAL_KWP.iter().find(|k| k.0 == *o) {
                out.push((Some(*name), 2..a.len()));
            }
        }
        ([0x09, 0x0D], [0x49, 0x0D, ..]) if a.len() > 3 => {
            out.push((Some("engine serial number"), 3..a.len()));
        }
        _ => {}
    }
    out
}

/// `r` without padding at either end.
fn trim(b: &[u8], r: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let pad = |c: &u8| matches!(c, 0 | 0x20 | 0xFF);
    let s = &b[r.clone()];
    let a = s.iter().take_while(|c| pad(c)).count();
    let z = s[a..].iter().rev().take_while(|c| pad(c)).count();
    r.start + a..r.end - z
}

#[derive(Default)]
struct Known {
    vins: Vec<([u8; 17], [u8; 17])>,
    serials: Vec<(String, Vec<u8>, Vec<u8>)>,
    /// Records changed, per original value.
    hits: BTreeMap<Vec<u8>, usize>,
}

impl Known {
    fn vin(&mut self, v: [u8; 17]) {
        if !self.vins.iter().any(|k| k.0 == v) {
            let fake = fake_vin(&v, self.vins.len() + 1);
            self.vins.push((v, fake));
        }
    }

    fn serial(&mut self, what: &str, b: &[u8]) {
        let blank = b.iter().all(|c| *c == b[0]);
        if b.is_empty() || blank || self.serials.iter().any(|s| s.1 == b) {
            return;
        }
        let fake = fake_serial(b, self.serials.len() + 1);
        self.serials.push((what.into(), b.to_vec(), fake));
    }

    /// Learn from an answer's fields, then from its text.
    fn learn(&mut self, q: &[u8], a: &[u8]) {
        for (name, r) in fields(q, a) {
            let r = trim(a, r);
            match name {
                None => {
                    if let Some(v) = as_vin(&a[r]) {
                        self.vin(v);
                    }
                }
                Some(n) => self.serial(n, &a[r]),
            }
        }
        if q.starts_with(&[0x09, 0x02]) {
            if let Some(at) = obd_vin(a) {
                self.vin(at.map(|i| a[i]));
            }
        }
        self.learn_text(a);
    }

    fn learn_text(&mut self, b: &[u8]) {
        for (s, e) in runs(b) {
            let run = &b[s..e];
            if self
                .vins
                .iter()
                .any(|k| run.windows(17).any(|w| w == k.0 || w == k.1))
            {
                continue;
            }
            // The whole run, else a VIN at either end of a longer one.
            let ends = [run.get(..17), run.len().checked_sub(17).map(|n| &run[n..])];
            for w in ends.into_iter().flatten() {
                if is_vin_like(&String::from_utf8_lossy(w)) {
                    if let Some(v) = as_vin(w) {
                        self.vin(v);
                        break;
                    }
                }
            }
        }
    }

    /// Replace everything known in `b`; `true` when something changed.
    fn clean(&mut self, q: &[u8], b: &mut [u8]) -> bool {
        let before = b.to_vec();
        if q.starts_with(&[0x09, 0x02]) {
            if let Some(at) = obd_vin(b) {
                let v = at.map(|i| b[i]);
                if let Some((_, fake)) = self.vins.iter().find(|k| k.0 == v) {
                    for (i, c) in at.iter().zip(fake) {
                        b[*i] = *c;
                    }
                    *self.hits.entry(v.to_vec()).or_default() += 1;
                }
            }
        }
        for (name, r) in fields(q, b) {
            let r = trim(b, r);
            if name.is_some() {
                if let Some((_, was, now)) = self.serials.iter().find(|s| s.1 == b[r.clone()]) {
                    b[r].copy_from_slice(now);
                    *self.hits.entry(was.clone()).or_default() += 1;
                }
            }
        }
        self.clean_anywhere(b, 6);
        b != before.as_slice()
    }

    /// Replace the known values and parts of a VIN of at least `part`
    /// characters wherever they stand.
    fn clean_anywhere(&mut self, b: &mut [u8], part: usize) {
        for (vin, fake) in &self.vins {
            let mut hit = false;
            let mut i = 0;
            while i < b.len() {
                // The longest piece of the VIN here that reaches into its
                // identifying end.
                let best = (0..17)
                    .map(|v| {
                        let n = vin[v..].iter().zip(&b[i..]).take_while(|(x, y)| x == y);
                        (n.count(), v)
                    })
                    .filter(|(n, v)| *n >= part && v + n > 11)
                    .max();
                match best {
                    Some((n, v)) => {
                        b[i..i + n].copy_from_slice(&fake[v..v + n]);
                        hit |= vin != fake;
                        i += n;
                    }
                    None => i += 1,
                }
            }
            if hit {
                *self.hits.entry(vin.to_vec()).or_default() += 1;
            }
        }
        for (_, was, now) in &self.serials {
            // Short or all-binary values could match by chance.
            let text = was.iter().all(|c| (0x20..0x7F).contains(c));
            if was.len() < if text { 6 } else { 8 } {
                continue;
            }
            let mut hit = false;
            let mut i = 0;
            while i + was.len() <= b.len() {
                if b[i..].starts_with(was) {
                    b[i..i + was.len()].copy_from_slice(now);
                    hit = true;
                    i += was.len();
                } else {
                    i += 1;
                }
            }
            if hit {
                *self.hits.entry(was.clone()).or_default() += 1;
            }
        }
    }

    fn clean_text(&mut self, s: &mut String) {
        let mut b = std::mem::take(s).into_bytes();
        // Replacements are ASCII for ASCII, so this stays valid UTF-8.
        if b.is_ascii() {
            self.clean_anywhere(&mut b, 6);
        }
        *s = String::from_utf8_lossy(&b).into_owned();
    }
}

/// Put `b`'s Subaru SSM packets' checksums right again after a change.
fn fix_ssm_checksums(before: &[u8], b: &mut [u8]) {
    let sum = |p: &[u8]| p.iter().fold(0u8, |s, x| s.wrapping_add(*x));
    let mut i = 0;
    while i + 5 <= b.len() {
        let end = i + 4 + usize::from(b[i + 3]);
        if b[i] == 0x80 && end < b.len() && sum(&before[i..end]) == before[end] {
            b[end] = sum(&b[i..end]);
            i = end + 1;
        } else {
            i += 1;
        }
    }
}

/// Capture, 29-bit flag and id: one sender's frames.
type FrameKey = (u32, bool, u32);

/// VINs spread over CAN frames: ISO-TP messages, and broadcasts that number
/// their frames in the first byte.
fn frame_vins(frames: &[&Frame]) -> Vec<[u8; 17]> {
    let mut out: Vec<[u8; 17]> = Vec::new();
    let mut messages: HashMap<FrameKey, (usize, Vec<u8>)> = HashMap::new();
    let mut parts: HashMap<FrameKey, BTreeMap<u8, Vec<u8>>> = HashMap::new();
    let mut look = |b: &[u8]| {
        let mut k = Known::default();
        k.learn_text(b);
        for (v, _) in k.vins {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    };
    for f in frames {
        let key = (f.c, f.x, f.i);
        let Some((&first, rest)) = f.d.split_first() else {
            continue;
        };
        match (first >> 4, rest.split_first()) {
            (1, Some((lo, data))) => {
                let len = usize::from(first & 15) << 8 | usize::from(*lo);
                messages.insert(key, (len, data.to_vec()));
            }
            (2, _) => {
                if let Some((len, m)) = messages.get_mut(&key) {
                    m.extend_from_slice(rest);
                    if m.len() >= *len {
                        m.truncate(*len);
                        look(m);
                        messages.remove(&key);
                    }
                }
            }
            _ => {}
        }
        if first < 8 {
            let p = parts.entry(key).or_default();
            if p.insert(first, rest.to_vec()).as_deref() != Some(rest) {
                look(&p.values().flatten().copied().collect::<Vec<u8>>());
            }
        }
    }
    out
}

/// Text in `b` that could be a serial number: 8 or more characters with at
/// least 5 digits, and no part number.
fn suspicious(b: &[u8]) -> Vec<String> {
    runs(b)
        .into_iter()
        .map(|(s, e)| String::from_utf8_lossy(&b[s..e]).into_owned())
        .filter(|t| {
            t.len() >= 8
                && t.bytes().filter(u8::is_ascii_digit).count() >= 5
                && !redact(t, &RedactContext::default()).contains(PART)
        })
        .collect()
}

/// The sanitized copy of `rec`, and what was done to it.
pub fn sanitize(rec: &Recording) -> (Recording, Report) {
    let mut known = Known::default();
    // First find every value, so one that is only recognisable in a later
    // answer is also replaced in the earlier ones.
    let mut frames: Vec<&Frame> = Vec::new();
    for (_, r) in rec.records() {
        match r {
            Record::X(x) => known.learn(&x.q, &x.a),
            Record::Late { a, .. } => known.learn(&[], a),
            Record::Kline { r, .. } => known.learn(&[], r),
            Record::Id { id: Some(id), .. } => {
                if let Some(v) = id.vin.as_deref().and_then(|v| as_vin(v.trim().as_bytes())) {
                    known.vin(v);
                }
                for (k, v) in &id.raw {
                    if k.to_ascii_lowercase().contains("serial") {
                        known.serial("serial number", v.trim().as_bytes());
                    }
                }
            }
            Record::F(f) => frames.push(f),
            _ => {}
        }
    }
    for v in frame_vins(&frames) {
        known.vin(v);
    }

    let mut out = Recording::default();
    let mut report = Report::default();
    let (mut blocks, mut unknown) = (0usize, 0usize);
    let mut ours: Vec<String> = Vec::new();
    for (v, f) in &known.vins {
        ours.extend([shown(v), shown(f)]);
    }
    ours.extend(known.serials.iter().map(|s| shown(&s.2)));
    for l in &rec.lines {
        let r = match l {
            Line::Header(h) => {
                let mut h = h.clone();
                h.sanitized = true;
                h.started_unix_ms = 0;
                known.clean_text(&mut h.note);
                out.lines.push(Line::Header(h));
                continue;
            }
            Line::Record(r) => r,
        };
        if let Record::Mem { t, c, addr, a, .. } = r {
            if !a.is_empty() {
                blocks += 1;
                out.lines.push(Line::Record(Record::Gap {
                    t: *t,
                    c: *c,
                    why: format!(
                        "a block read of {} bytes at 0x{addr:X}, removed by sanitize",
                        a.len()
                    ),
                }));
                continue;
            }
        }
        let mut r = r.clone();
        let mut e = None;
        match &mut r {
            Record::X(x) => {
                known.clean(&x.q, &mut x.a);
                // A request can only name a value that was read before.
                known.clean_anywhere(&mut x.q, 6);
                for t in suspicious(&x.a) {
                    let line = format!("{t} (answer to {})", hex::encode(&x.q));
                    let known = ours
                        .iter()
                        .any(|o| o.contains(&t) || t.contains(o.as_str()));
                    if !known && !report.check.contains(&line) {
                        report.check.push(line);
                    }
                }
                e = x.e.as_mut();
            }
            Record::Late { a, .. } => {
                known.clean(&[], a);
            }
            Record::Kline { r, .. } => {
                let before = r.clone();
                if known.clean(&[], r) {
                    fix_ssm_checksums(&before, r);
                }
            }
            Record::F(f) => known.clean_anywhere(&mut f.d, 4),
            Record::Id { id, e: failed, .. } => {
                if let Some(id) = id {
                    for s in [
                        &mut id.vin,
                        &mut id.hw_number,
                        &mut id.sw_number,
                        &mut id.supplier,
                        &mut id.ecu_name,
                    ]
                    .into_iter()
                    .flatten()
                    .chain(id.raw.values_mut())
                    {
                        known.clean_text(s);
                    }
                }
                e = failed.as_mut();
            }
            Record::Open(o) => e = o.e.as_mut(),
            Record::Volt { e: failed, .. }
            | Record::Mem { e: failed, .. }
            | Record::Mon { e: failed, .. } => e = failed.as_mut(),
            Record::Unknown => {
                unknown += 1;
                continue;
            }
            Record::Close { .. } | Record::Gap { .. } | Record::End { .. } => {}
        }
        if let Some(m) = e.and_then(|e| e.text_mut()) {
            known.clean_text(m);
        }
        out.lines.push(Line::Record(r));
    }

    let hits = |v: &[u8]| known.hits.get(v).copied().unwrap_or(0);
    for (v, f) in known.vins.iter().filter(|(v, f)| v != f) {
        report.changes.push(Change {
            what: "VIN".into(),
            was: mask(v),
            now: shown(f),
            records: hits(v),
        });
    }
    for (what, v, f) in known.serials.iter().filter(|(_, v, f)| v != f) {
        report.changes.push(Change {
            what: what.clone(),
            was: mask(v),
            now: shown(f),
            records: hits(v),
        });
    }
    report
        .removed
        .push("the date and time it was recorded".into());
    if blocks > 0 {
        report
            .removed
            .push(format!("the contents of {blocks} block read(s)"));
    }
    if unknown > 0 {
        report.removed.push(format!(
            "{unknown} record(s) of a kind this version does not know"
        ));
    }
    if rec.damaged > 0 || rec.cut_off {
        report.removed.push("lines that could not be read".into());
    }
    (out, report)
}
