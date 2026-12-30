use super::*;
use quick_xml::{
    Reader,
    events::{BytesStart, Event as Xml},
};
use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use zip::ZipArchive;

pub fn part(z: &mut ZipArchive<File>, name: &str) -> Result<String> {
    Ok(String::from_utf8(limited(z.by_name(name)?, 64 << 20)?)?)
}
pub fn attr<'a>(n: roxmltree::Node<'a, 'a>, key: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == key).map(|a| a.value())
}
pub fn relations(z: &mut ZipArchive<File>, name: &str) -> Result<BTreeMap<String, String>> {
    let xml = part(z, name)?;
    let doc = roxmltree::Document::parse(&xml)?;
    Ok(doc
        .descendants()
        .filter_map(|n| {
            if n.attribute("TargetMode") == Some("External") {
                return None;
            }
            Some((n.attribute("Id")?.into(), n.attribute("Target")?.into()))
        })
        .collect())
}
fn a(e: &BytesStart, key: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == key)
        .map(|a| String::from_utf8_lossy(&a.value).into_owned())
}
fn num(e: &BytesStart, key: &[u8]) -> usize {
    a(e, key)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .clamp(1, 1048576)
}
fn cell(s: &str) -> (usize, usize) {
    let mut col = 0usize;
    let mut row = 0usize;
    for c in s.bytes() {
        if c.is_ascii_alphabetic() {
            col = (col * 26 + (c.to_ascii_uppercase() - 64) as usize).min(16384)
        }
        if c.is_ascii_digit() {
            row = (row * 10 + (c - 48) as usize).min(1048576)
        }
    }
    (row.saturating_sub(1), col.saturating_sub(1))
}
type Merge = (usize, usize, usize, usize);
struct Sheet {
    rows: BTreeMap<usize, (u64, usize)>,
    merges: Vec<Merge>,
    height: usize,
}
fn next_string(reader: &mut Reader<impl BufRead>) -> Result<String> {
    let mut buf = Vec::new();
    let mut value = String::new();
    let mut capture = false;
    loop {
        match reader.read_event_into(&mut buf)? {
            Xml::Start(e) if e.local_name().as_ref() == b"t" => capture = true,
            Xml::Text(e) if capture => value.push_str(&e.decode()?),
            Xml::GeneralRef(e) if capture => {
                value.push_str(&quick_xml::escape::unescape(&format!("&{};", e.decode()?))?)
            }
            Xml::End(e) if e.local_name().as_ref() == b"t" => capture = false,
            Xml::End(e) if e.local_name().as_ref() == b"si" => return Ok(value),
            Xml::Eof => anyhow::bail!("Missing shared string"),
            _ => {}
        }
        buf.clear();
    }
}
fn csv_reader(r: impl Read) -> csv::Reader<impl Read> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(r)
}
pub struct Table {
    data: BufWriter<File>,
    written: u64,
    csv_rows: Vec<u64>,
    first_column: Option<usize>,
    encoding: Option<&'static encoding_rs::Encoding>,
    last_view: Option<View>,
    sheets: Vec<Sheet>,
    shared: Vec<String>,
}
impl Table {
    fn progress(&mut self, j: &Job, force: bool) -> Result<()> {
        let v = *j.view.lock().unwrap();
        if force || self.last_view.is_none_or(|old| !old.same_view(v)) {
            self.last_view = Some(v);
            j.show(Kind::Table, self.scene(v, j)?);
            if self.encoding.is_none() {
                self.data.seek(SeekFrom::Start(self.written))?;
            }
        }
        Ok(())
    }
    fn sheet(&mut self) {
        self.sheets.push(Sheet {
            rows: BTreeMap::new(),
            merges: vec![],
            height: 0,
        })
    }
    // Store sparse row records on disk. Repeated ODS rows and cells share one record.
    fn row(&mut self, index: usize, repeat: usize, cells: &[(usize, usize, String)]) -> Result<()> {
        let sheet = self.sheets.last_mut().context("Missing sheet")?;
        sheet.height = sheet.height.max(index + repeat);
        if cells.is_empty() {
            return Ok(());
        }
        let pos = self.written;
        ensure!(pos < 2 << 30 && sheet.rows.len() < 4_000_000, "Sheet limit");
        sheet.rows.insert(index, (pos, repeat));
        let w = &mut self.data;
        self.written += 4;
        w.write_all(&(cells.len() as u32).to_le_bytes())?;
        for (c, n, s) in cells {
            for u in [*c, *n, s.len()] {
                w.write_all(&(u as u32).to_le_bytes())?
            }
            self.written += 12 + s.len() as u64;
            w.write_all(s.as_bytes())?
        }

        Ok(())
    }
    pub fn new(path: &Path, j: &Job) -> Result<Self> {
        let f = File::open(path)?;
        let mut t = Self {
            data: BufWriter::with_capacity(
                256 << 10,
                if ext(path) == "csv" {
                    File::open(path)?
                } else {
                    #[cfg(windows)]
                    {
                        tempfile::tempfile()?
                    }
                    #[cfg(target_os = "android")]
                    {
                        tempfile::tempfile_in(
                            preview::TEMP
                                .get()
                                .context("Missing application directory")?,
                        )?
                    }
                },
            ),
            written: 0,
            csv_rows: vec![],
            first_column: None,
            encoding: None,
            last_view: None,
            sheets: vec![],
            shared: vec![],
        };
        match ext(path).as_str() {
            "csv" => {
                let mut input = BufReader::new(f);
                let enc = text::encoding(input.fill_buf()?)?;
                t.encoding = Some(enc);
                let mut reader =
                    csv_reader(input.take(if j.thumbnail { 4 << 20 } else { u64::MAX }));
                t.sheet();
                let mut record = csv::ByteRecord::new();
                // Store byte positions only. CSV quoting and embedded newlines
                // make splitting the source on newlines incorrect.
                while !j.stopped() && reader.read_byte_record(&mut record)? {
                    let i = t.csv_rows.len();
                    ensure!(i < 16_000_000, "CSV row limit");
                    t.csv_rows.push(record.position().unwrap().byte());
                    t.sheets[0].height = i + 1;
                    if j.thumbnail && i >= j.rows() {
                        break;
                    }
                    if i == 127 || i % 8192 == 8191 {
                        t.progress(j, i == 127)?;
                    }
                }
                ensure!(!t.csv_rows.is_empty(), "Empty CSV");
            }
            "ods" => {
                let mut z = ZipArchive::new(f)?;
                t.xml(z.by_name("content.xml")?, true, j, &mut || {
                    anyhow::bail!("Unexpected shared string")
                })?
            }
            _ => {
                let mut z = ZipArchive::new(f)?;
                // Keep an independent ZIP cursor and pull shared strings only
                // as far as the worksheet has referenced. No full XML DOM.
                let mut strings = ZipArchive::new(File::open(path)?)?;
                let mut shared = strings.by_name("xl/sharedStrings.xml").ok().map(|file| {
                    let mut r = Reader::from_reader(BufReader::new(file.take(256 << 20)));
                    r.config_mut().expand_empty_elements = true;
                    r
                });
                let rel = relations(&mut z, "xl/_rels/workbook.xml.rels")?;
                let xml = part(&mut z, "xl/workbook.xml")?;
                let doc = roxmltree::Document::parse(&xml)?;
                for sheet in doc.descendants().filter(|n| n.tag_name().name() == "sheet") {
                    if j.stopped() || (j.thumbnail && !t.sheets.is_empty()) {
                        break;
                    }
                    if let Some(target) = attr(sheet, "id").and_then(|id| rel.get(id)) {
                        let name = if let Some(stripped) = target.strip_prefix('/') {
                            stripped.into()
                        } else {
                            format!("xl/{target}")
                        };
                        let file = z.by_name(&name)?;
                        t.sheet();
                        t.xml(file, false, j, &mut || {
                            next_string(shared.as_mut().context("No shared strings")?)
                        })?;
                    }
                }
            }
        }
        ensure!(!t.sheets.is_empty(), "No sheets");
        t.data.flush()?;
        trace!("index bytes={} rows={}", t.written, t.sheets[0].height);
        Ok(t)
    }
    fn xml(
        &mut self,
        input: impl Read,
        ods: bool,
        j: &Job,
        read_shared: &mut impl FnMut() -> Result<String>,
    ) -> Result<()> {
        let mut r = Reader::from_reader(BufReader::new(input.take(2 << 30)));
        r.config_mut().expand_empty_elements = true;
        let mut buf = vec![];
        let mut cells = vec![];
        let mut value = String::new();
        let (mut row, mut col, mut nr, mut nc) = (0, 0, 1, 1);
        let mut inside = false;
        let mut capture = false;
        let mut shared = false;
        while !j.stopped() {
            match r.read_event_into(&mut buf)? {
                Xml::Start(e) => match e.local_name().as_ref() {
                    b"table" if ods => {
                        if j.thumbnail && !self.sheets.is_empty() {
                            break;
                        }
                        self.sheet();
                        row = 0
                    }
                    b"row" | b"table-row" => {
                        cells.clear();
                        col = 0;
                        if !ods && a(&e, b"r").is_some() {
                            row = num(&e, b"r") - 1
                        }
                        nr = num(&e, b"number-rows-repeated")
                    }
                    b"c" | b"table-cell" | b"covered-table-cell" => {
                        inside = true;
                        value.clear();
                        shared = a(&e, b"t").as_deref() == Some("s");
                        if let Some(addr) = a(&e, b"r") {
                            col = cell(&addr).1
                        }
                        nc = num(&e, b"number-columns-repeated").min(16384);
                        let x = num(&e, b"number-columns-spanned");
                        let y = num(&e, b"number-rows-spanned");
                        if x * y > 1
                            && let Some(s) = self.sheets.last_mut()
                        {
                            s.merges.push((row, col, row + y - 1, col + x - 1))
                        }
                    }
                    b"p" | b"v" | b"t" if inside => capture = true,
                    b"mergeCell" => {
                        if let Some(range) = a(&e, b"ref")
                            && let Some((l, h)) = range.split_once(':')
                        {
                            let (y, x) = cell(l);
                            let (yy, xx) = cell(h);
                            if yy >= y && xx >= x {
                                self.sheets.last_mut().unwrap().merges.push((y, x, yy, xx))
                            }
                        }
                    }
                    _ => {}
                },
                Xml::Text(e) if capture => value.push_str(&e.decode()?),
                Xml::GeneralRef(e) if capture => {
                    value.push_str(&quick_xml::escape::unescape(&format!("&{};", e.decode()?))?)
                }
                Xml::End(e) => match e.local_name().as_ref() {
                    b"p" | b"v" | b"t" => capture = false,
                    b"c" | b"table-cell" | b"covered-table-cell" => {
                        inside = false;
                        if shared {
                            let index = value.parse::<usize>()?;
                            ensure!(index < 4_000_000, "Shared string limit");
                            while self.shared.len() <= index {
                                ensure!(!j.stopped(), "Cancelled");
                                self.shared.push(read_shared()?);
                            }
                            value.insert(0, '\0')
                        }
                        if !value.is_empty() {
                            cells.push((col, nc, std::mem::take(&mut value)))
                        }
                        col += nc;
                    }
                    b"row" | b"table-row" => {
                        self.row(row, nr, &cells)?;
                        row += nr;
                        if j.thumbnail
                            && let Some(&(c, _, _)) = cells.first()
                        {
                            self.first_column = Some(c.min(self.first_column.unwrap_or(c)))
                        }
                        if j.thumbnail
                            && self.sheets[0]
                                .rows
                                .first_key_value()
                                .is_some_and(|(&first, _)| row >= first + j.rows())
                        {
                            break;
                        }
                        let initial = self.last_view.is_none() && row >= 128;
                        if initial || row % 1024 == 0 {
                            self.progress(j, initial)?;
                        }
                    }
                    _ => {}
                },
                Xml::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        Ok(())
    }
    pub fn scene(&mut self, mut v: View, j: &Job) -> Result<Scene> {
        let sheet = &self.sheets[v.page.min(self.sheets.len() - 1)];
        let w = 158. * v.z;
        let h = 29. * v.z;
        if j.thumbnail
            && let Some((&row, _)) = sheet.rows.first_key_value()
        {
            v.y = row as f64 * h as f64;
            v.x = self.first_column.unwrap_or_default() as f32 * w;
        }
        let x = v.x.max(0.);
        let first = (v.y / h as f64) as usize;
        let left = (x / w) as usize;
        let bottom = first + (v.h / h) as usize + 2;
        let right = left + (v.w / w) as usize + 2;
        let mut s = Scene {
            height: sheet.height as f64 * h as f64,
            pages: self.sheets.len(),
            ..Default::default()
        };
        let merges: Vec<_> = sheet
            .merges
            .iter()
            .copied()
            .filter(|&(r, c, b, d)| r < bottom && b >= first && c < right && d >= left)
            .collect();
        let mut rows: Vec<_> = (first..bottom.min(sheet.height)).collect();
        rows.extend(merges.iter().map(|m| m.0));
        rows.sort_unstable();
        rows.dedup();
        self.data.flush()?;
        let file = self.data.get_mut();
        let (mut csv, mut reader) = if let Some(&offset) = self.csv_rows.get(first) {
            file.seek(SeekFrom::Start(offset))?;
            (
                Some(csv_reader(file.take(if j.thumbnail {
                    4 << 20
                } else {
                    u64::MAX
                }))),
                None,
            )
        } else {
            (None, Some(BufReader::new(file)))
        };
        let mut record = csv::ByteRecord::new();
        for row in rows {
            let mut values = BTreeMap::new();
            if let Some((csv, enc)) = csv.as_mut().zip(self.encoding) {
                if csv.read_byte_record(&mut record)? {
                    for (i, b) in record.iter().enumerate().take(right).skip(left) {
                        if !b.is_empty() {
                            values.insert(i, enc.decode(&b[..b.len().min(1024)]).0.into_owned());
                        }
                    }
                }
            } else if let Some((&start, &(pos, n))) = sheet.rows.range(..=row).next_back()
                && row < start + n
            {
                let reader = reader.as_mut().unwrap();
                reader.seek(SeekFrom::Start(pos))?;
                fn number(r: &mut impl Read) -> Result<usize> {
                    let mut b = [0; 4];
                    r.read_exact(&mut b)?;
                    Ok(u32::from_le_bytes(b) as _)
                }
                for _ in 0..number(reader)? {
                    let c = number(reader)?;
                    let span = number(reader)?;
                    let len = number(reader)?;
                    if (c < right && c + span > left)
                        || merges.iter().any(|m| m.0 == row && m.1 == c)
                    {
                        let mut b = vec![0; len];
                        reader.read_exact(&mut b)?;
                        let mut val = String::from_utf8(b)?;
                        if let Some(i) =
                            val.strip_prefix('\0').and_then(|s| s.parse::<usize>().ok())
                        {
                            val = self.shared.get(i).cloned().unwrap_or_default()
                        }
                        val.truncate(val.floor_char_boundary(2048));
                        values.insert(c, val.clone());
                        for col in c.max(left)..(c + span).min(right) {
                            values.insert(col, val.clone());
                        }
                    } else {
                        reader.seek_relative(len as i64)?
                    }
                }
            }
            let mut cols: Vec<_> = (left..right).collect();
            cols.extend(
                merges
                    .iter()
                    .filter(|m| m.0 == row && m.1 < left)
                    .map(|m| m.1),
            );
            for col in cols {
                let (mut width, mut height) = (w, h);
                if let Some(&(r, c, b, d)) = merges
                    .iter()
                    .find(|&&(r, c, b, d)| row >= r && row <= b && col >= c && col <= d)
                {
                    if (row, col) != (r, c) {
                        continue;
                    }
                    width *= 1. + (d - c) as f32;
                    height *= 1. + (b - r) as f32
                }
                let a = col as f32 * w - x;
                let y = (row as f64 * h as f64 - v.y) as f32;
                s.fill(
                    [a, y, width - 1., height - 1.],
                    if row % 2 == 0 { 0x232933 } else { 0x1e232d },
                );
                if let Some(value) = values.get(&col) {
                    s.label(
                        [a + 5. * v.z, y + 2. * v.z, width - 10. * v.z, height],
                        16. * v.z,
                        vec![Span::new(value, INK)],
                    )
                }
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_positions_reopen_multiline_records() -> Result<()> {
        let data = b"a,b\r\n\"two\r\nlines\",2\r\nc,3\r\n";
        let rows = csv_reader(data.as_slice())
            .byte_records()
            .collect::<csv::Result<Vec<_>>>()?;
        assert_eq!(rows.len(), 3);
        for row in rows {
            let at = row.position().unwrap().byte() as usize;
            let again = csv_reader(&data[at..]).byte_records().next().unwrap()?;
            assert_eq!(again, row);
        }
        Ok(())
    }
    #[test]
    fn shared_strings_resolve_rich_runs_and_entities() -> Result<()> {
        let mut reader = Reader::from_str(
            "<sst><si><r><t>中文 &amp; </t></r><r><t>ABC</t></r></si><si><t>next</t></si></sst>",
        );
        assert_eq!(next_string(&mut reader)?, "中文 & ABC");
        assert_eq!(next_string(&mut reader)?, "next");
        assert!(next_string(&mut reader).is_err());
        assert_eq!(cell("XFD1048576"), (1048575, 16383));
        Ok(())
    }
}
