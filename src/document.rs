use super::*;
use pulldown_cmark::{CodeBlockKind, Event as Md, Options, Parser, Tag, TagEnd};
use roxmltree::{Document as Xml, Node};
use std::collections::BTreeMap;
use table::{attr, part, relations};
use zip::ZipArchive;
enum Block {
    Text(Vec<Span>, f32),
    Row(Vec<String>),
    Image(Pic),
    Rule,
    Break,
}
enum Shape {
    Text(Vec<Span>, f32),
    Image(Pic),
    Fill(u32, bool),
}
struct Slide {
    size: [f32; 2],
    items: Vec<(Rect, Shape)>,
}
#[derive(Default)]
pub struct Document {
    blocks: Vec<Block>,
    slides: Vec<Slide>,
    budget: usize,
    layout: Option<Arc<Layout>>,
}
pub struct Layout {
    width: f32,
    pub zoom: f32,
    offsets: Vec<f64>,
}
impl Layout {
    // Undo proportional scrolling, then follow the same block through line wrapping.
    pub fn relocate(&self, old: &Self, y: f64) -> f64 {
        if old.zoom == self.zoom || self.offsets.len() != old.offsets.len() {
            return y;
        }
        let top = y * old.zoom as f64 / self.zoom as f64;
        let next = old.offsets.partition_point(|&offset| offset <= top);
        if next == 0 || next == old.offsets.len() {
            return top;
        }
        let i = next - 1;
        let fraction = (top - old.offsets[i]) / (old.offsets[next] - old.offsets[i]);
        self.offsets[i] + fraction * (self.offsets[next] - self.offsets[i])
    }
}
impl Document {
    pub fn new(path: &Path, j: &Job) -> Result<Self> {
        let mut d = Self::default();
        let e = ext(path);
        if matches!(e.as_str(), "md" | "markdown" | "mdown") {
            d.markdown(
                &text::decode(&limited(
                    File::open(path)?.take(if j.thumbnail { 256 << 10 } else { u64::MAX }),
                    32 << 20,
                )?)?,
                path.parent(),
                j,
            );
        } else {
            let mut z = ZipArchive::new(File::open(path)?)?;
            let odp = e == "odp";
            if e == "pptx" {
                let xml = part(&mut z, "ppt/presentation.xml")?;
                let pres = Xml::parse(&xml)?;
                let rel = relations(&mut z, "ppt/_rels/presentation.xml.rels")?;
                let dim = find(pres.root(), "sldSz").context("No slide size")?;
                let size = [number(dim, "cx"), number(dim, "cy")];
                for id in pres.descendants().filter(|n| name(*n) == "sldId") {
                    if j.stopped() {
                        break;
                    }
                    let Some(file) = id
                        .attributes()
                        .find(|a| a.name() == "id" && a.namespace().is_some())
                        .and_then(|a| rel.get(a.value()))
                    else {
                        continue;
                    };
                    let path = if let Some(stripped) = file.strip_prefix('/') {
                        stripped.into()
                    } else {
                        format!("ppt/{file}")
                    };
                    let xml = part(&mut z, &path)?;
                    let doc = Xml::parse(&xml)?;
                    let (folder, base) = path.rsplit_once('/').context("Slide path")?;
                    let rel = relations(&mut z, &format!("{folder}/_rels/{base}.rels"))
                        .unwrap_or_default();
                    d.slide(doc.root(), size, false, &rel, &mut z);
                    if j.thumbnail {
                        break;
                    }
                }
            } else {
                let xml = part(
                    &mut z,
                    if e == "docx" {
                        "word/document.xml"
                    } else {
                        "content.xml"
                    },
                )?;
                let doc = Xml::parse(&xml)?;
                if odp {
                    let mut size = [28., 21.];
                    if let Ok(styles) = part(&mut z, "styles.xml")
                        && let Ok(styles) = Xml::parse(&styles)
                        && let Some(dim) = find(styles.root(), "page-layout-properties")
                    {
                        size = [number(dim, "page-width"), number(dim, "page-height")]
                    }
                    for page in doc.descendants().filter(|n| name(*n) == "page") {
                        d.slide(page, size, true, &BTreeMap::new(), &mut z);
                        if j.thumbnail {
                            break;
                        }
                    }
                } else {
                    let rel = relations(&mut z, "word/_rels/document.xml.rels").unwrap_or_default();
                    let body = find(doc.root(), "body").context("Missing body")?;
                    for n in body.descendants().filter(|n| n.is_element()) {
                        if j.thumbnail && d.blocks.len() >= j.rows() {
                            break;
                        }
                        if j.stopped() {
                            break;
                        }
                        if n.ancestors()
                            .skip(1)
                            .any(|p| matches!(name(p), "tbl" | "table"))
                        {
                            continue;
                        }
                        match name(n) {
                            "p" | "h" => {
                                let heading = name(n) == "h"
                                    || find(n, "pStyle")
                                        .and_then(|s| attr(s, "val"))
                                        .is_some_and(|s| s.starts_with("Heading") || s == "Title");
                                let mut spans = runs(n, INK);
                                let size = if heading {
                                    for s in &mut spans {
                                        s.bold = true
                                    }
                                    26.
                                } else {
                                    font_size(n, 17.)
                                };
                                if !spans.is_empty() {
                                    d.blocks.push(Block::Text(spans, size))
                                }
                                for img in n
                                    .descendants()
                                    .filter(|p| matches!(name(*p), "blip" | "image"))
                                {
                                    if let Some(pic) = d.embedded(img, &rel, &mut z, "word") {
                                        d.blocks.push(Block::Image(pic))
                                    }
                                }
                                if n.descendants().any(|b| {
                                    name(b) == "br" && attr(b, "type") == Some("page")
                                        || name(b) == "lastRenderedPageBreak"
                                }) {
                                    d.blocks.push(Block::Break)
                                }
                            }
                            "tbl" | "table" => {
                                for row in n
                                    .descendants()
                                    .filter(|r| matches!(name(*r), "tr" | "table-row"))
                                {
                                    if j.thumbnail && d.blocks.len() >= j.rows() {
                                        break;
                                    }
                                    d.blocks.push(Block::Row(
                                        row.children()
                                            .filter(|c| matches!(name(*c), "tc" | "table-cell"))
                                            .map(content)
                                            .collect(),
                                    ))
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        ensure!(!d.slides.is_empty() || !d.blocks.is_empty(), "No content");
        Ok(d)
    }
    fn embedded(
        &mut self,
        img: Node,
        rel: &BTreeMap<String, String>,
        z: &mut ZipArchive<File>,
        dir: &str,
    ) -> Option<Pic> {
        if self.budget > 256 << 20 {
            return None;
        }
        let path = if let Some(h) = attr(img, "href") {
            h.trim_start_matches("./").to_owned()
        } else {
            let target = rel.get(attr(img, "embed")?)?;
            if let Some(stripped) = target.strip_prefix('/') {
                stripped.to_string()
            } else {
                format!("{dir}/{}", target.trim_start_matches("../"))
            }
        };
        let bytes = limited(z.by_name(&path).ok()?, 32 << 20).ok()?;
        let p = picture::decode(&bytes, &ext(Path::new(&path))).ok()?;
        self.budget += p.len();
        Some(p)
    }
    fn slide(
        &mut self,
        node: Node,
        size: [f32; 2],
        ods: bool,
        rel: &BTreeMap<String, String>,
        z: &mut ZipArchive<File>,
    ) {
        let size = if size[0] > 0. && size[1] > 0. {
            size
        } else {
            [16., 9.]
        };
        let mut slide = Slide {
            size,
            items: vec![],
        };
        let mut fallback = 0.07;
        for n in node.descendants().filter(|n| {
            matches!(
                name(*n),
                "sp" | "pic" | "graphicFrame" | "frame" | "rect" | "ellipse" | "custom-shape"
            )
        }) {
            let mut r = if ods {
                [
                    number(n, "x"),
                    number(n, "y"),
                    number(n, "width"),
                    number(n, "height"),
                ]
            } else if let Some(tr) = find(n, "xfrm")
                && let (Some(off), Some(ex)) = (find(tr, "off"), find(tr, "ext"))
            {
                [
                    number(off, "x"),
                    number(off, "y"),
                    number(ex, "cx"),
                    number(ex, "cy"),
                ]
            } else {
                [0.; 4]
            };
            if r[2] <= 0. || r[3] <= 0. {
                r = [
                    size[0] * 0.07,
                    size[1] * fallback,
                    size[0] * 0.86,
                    size[1] * 0.25,
                ];
                fallback += 0.28
            }
            if let Some(img) = find(n, if ods { "image" } else { "blip" })
                && let Some(p) = self.embedded(img, rel, z, "ppt")
            {
                slide.items.push((r, Shape::Image(p)));
                continue;
            }
            let geom = find(n, "prstGeom")
                .and_then(|p| attr(p, "prst"))
                .unwrap_or(name(n));
            let fill = find(n, "spPr").and_then(|p| find(p, "solidFill"));
            if fill.is_some()
                || matches!(geom, "rect" | "ellipse" | "roundRect")
                    && find(n, "noFill").is_none()
                    && content(n).is_empty()
            {
                let color = fill
                    .and_then(|f| find(f, "srgbClr"))
                    .and_then(|c| attr(c, "val"))
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                    .unwrap_or(0x689aca);
                slide.items.push((r, Shape::Fill(color, geom == "ellipse")))
            }
            let mut spans = vec![];
            for p in n.descendants().filter(|p| name(*p) == "p") {
                if !spans.is_empty() {
                    spans.push(Span::new("\n", 0))
                }
                spans.extend(runs(p, 0x151820))
            }
            if !spans.is_empty() {
                let pts = find(n, "rPr")
                    .map(|p| number(p, "sz") / 100.)
                    .filter(|s| *s > 0.)
                    .unwrap_or(20.);
                let h = if ods { pts * 2.54 / 72. } else { pts * 12700. };
                slide.items.push((r, Shape::Text(spans, h)))
            }
        }
        self.slides.push(slide)
    }
    pub fn markdown(&mut self, src: &str, root: Option<&Path>, j: &Job) {
        let mut images = BTreeMap::<PathBuf, Pic>::new();
        let mut current = vec![];
        let mut size = 18.;
        let mut list = Vec::<Option<u64>>::new();
        let (mut quote, mut bold, mut italic, mut link, mut image, mut cell) =
            (false, false, false, false, false, false);
        let mut code: Option<text::Code> = None;
        let mut row = vec![];
        let flush = |cur: &mut Vec<Span>, size, blocks: &mut Vec<Block>| {
            if !cur.is_empty() {
                blocks.push(Block::Text(std::mem::take(cur), size))
            }
        };
        for ev in Parser::new_ext(src, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
            if j.thumbnail && self.blocks.len() >= j.rows() {
                break;
            }
            if j.stopped() {
                break;
            }
            match ev {
                Md::Start(tag) => match tag {
                    Tag::Heading { level, .. } => size = 36. - (level as u8 as f32 - 1.) * 3.,
                    Tag::Strong => bold = true,
                    Tag::Emphasis => italic = true,
                    Tag::Link { .. } => link = true,
                    Tag::BlockQuote(_) => quote = true,
                    Tag::List(n) => list.push(n),
                    Tag::Item => {
                        flush(&mut current, size, &mut self.blocks);
                        let mut prefix = "    ".repeat(list.len().saturating_sub(1));
                        if let Some(Some(i)) = list.last_mut() {
                            prefix += &format!("{i}.  ");
                            *i += 1
                        } else {
                            prefix += "•  "
                        }
                        current.push(Span::new(prefix, BLUE))
                    }
                    Tag::CodeBlock(k) => {
                        code = Some(text::Code::new(match &k {
                            CodeBlockKind::Fenced(lang) => {
                                lang.split_whitespace().next().unwrap_or("")
                            }
                            _ => "",
                        }))
                    }
                    Tag::TableCell => cell = true,
                    Tag::Image { dest_url, .. } => {
                        image = true;
                        if self.budget < 256 << 20
                            && let Some(root) = root
                            && let Ok(p) = local(root, &dest_url)
                        {
                            let pic = if let Some(cached) = images.get(&p) {
                                cached.clone()
                            } else if let Ok(f) = File::open(&p)
                                && let Ok(b) = limited(f, 32 << 20)
                                && let Ok(pic) = picture::decode(&b, &ext(&p))
                            {
                                self.budget += pic.len();
                                images.insert(p, pic.clone());
                                pic
                            } else {
                                continue;
                            };
                            flush(&mut current, size, &mut self.blocks);
                            self.blocks.push(Block::Image(pic))
                        }
                    }
                    _ => {}
                },
                Md::End(tag) => match tag {
                    TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_) => {
                        flush(&mut current, size, &mut self.blocks);
                        size = 18.
                    }
                    TagEnd::BlockQuote(_) => quote = false,
                    TagEnd::Strong => bold = false,
                    TagEnd::Emphasis => italic = false,
                    TagEnd::Link => link = false,
                    TagEnd::Image => image = false,
                    TagEnd::CodeBlock => code = None,
                    TagEnd::List(_) => {
                        list.pop();
                    }
                    TagEnd::TableCell => {
                        row.push(current.drain(..).map(|s| s.value).collect());
                        cell = false
                    }
                    TagEnd::TableRow | TagEnd::TableHead => {
                        self.blocks.push(Block::Row(std::mem::take(&mut row)))
                    }
                    _ => {}
                },
                Md::Text(s) if !image => {
                    if let Some(c) = &mut code {
                        for line in s.split_inclusive('\n') {
                            self.blocks.push(Block::Text(c.line(line), 16.))
                        }
                    } else {
                        if quote && current.is_empty() && !cell {
                            current.push(Span::new("┃  ", BLUE))
                        }
                        current.push(Span {
                            bold: bold || size > 18.,
                            italic: italic || quote,
                            ..Span::new(
                                s,
                                if link {
                                    BLUE
                                } else if quote {
                                    0xafbdca
                                } else {
                                    INK
                                },
                            )
                        })
                    }
                }
                Md::Code(s) => current.push(Span {
                    mono: true,
                    ..Span::new(s, 0xf6c482)
                }),
                Md::HardBreak => current.push(Span::new("\n", INK)),
                Md::SoftBreak => current.push(Span::new(" ", INK)),
                Md::Rule => self.blocks.push(Block::Rule),
                _ => {}
            }
        }
        flush(&mut current, size, &mut self.blocks)
    }
    pub fn scene(&mut self, v: View) -> Result<(Kind, Scene)> {
        let mut s = Scene::default();
        if !self.slides.is_empty() {
            s.pages = self.slides.len();
            let slide = &self.slides[v.page.min(s.pages - 1)];
            let [w, h] = slide.size;
            let r = v.fit(w, h);
            let k = r[2] / w;
            s.fill(r, 0xffffff);
            for ([x, y, a, b], shape) in &slide.items {
                let rect = [r[0] + x * k, r[1] + y * k, a * k, b * k];
                if !v.visible(rect) {
                    continue;
                }
                match shape {
                    Shape::Fill(c, false) => s.fill(rect, *c),
                    Shape::Fill(c, true) => {
                        for i in 0..96 {
                            let t = (i as f32 + 0.5) / 48. - 1.;
                            let w = (1. - t * t).sqrt() * rect[2];
                            s.fill(
                                [
                                    rect[0] + (rect[2] - w) / 2.,
                                    rect[1] + rect[3] * i as f32 / 96.,
                                    w,
                                    rect[3] / 96. + 0.5,
                                ],
                                *c,
                            )
                        }
                    }
                    Shape::Image(p) => s.pic(rect, p.clone()),
                    Shape::Text(spans, size) => s.labels.push(Label {
                        rect,
                        size: size * k,
                        spans: spans.clone(),
                        wrap: true,
                    }),
                }
            }
            return Ok((Kind::Slides, s));
        }
        let z = v.z;
        let w = (v.w - 60.).max(60.).min(940. * z);
        let x = (v.w - w) / 2. - v.x;
        if self
            .layout
            .as_ref()
            .is_none_or(|layout| (layout.width, layout.zoom) != (w, z))
        {
            let mut offsets = vec![24f64];
            for block in &self.blocks {
                let height = match block {
                    Block::Text(spans, size) => {
                        let size = size * z;
                        let units =
                            spans
                                .iter()
                                .flat_map(|s| s.value.chars())
                                .fold(0., |sum, c| {
                                    sum + if c == '\n' {
                                        w / size
                                    } else if c.is_ascii() {
                                        0.61
                                    } else {
                                        1.05
                                    }
                                });
                        (units * size / w).ceil().max(1.) * size * 1.35
                    }
                    Block::Image(p) => {
                        w.min(p.width() as f32 * z) * p.height() as f32 / p.width() as f32
                    }
                    Block::Rule => 4.,
                    Block::Break => 38. * z,
                    Block::Row(_) => 30. * z,
                };
                let gap = if matches!(block, Block::Row(_)) {
                    1.
                } else {
                    10. * z
                };
                offsets.push(offsets.last().unwrap() + (height + gap) as f64);
            }
            self.layout = Some(Arc::new(Layout {
                width: w,
                zoom: z,
                offsets,
            }));
        }
        let layout = self.layout.as_ref().unwrap();
        s.blocks = Some(layout.clone());
        let offsets = &layout.offsets;
        let first = offsets.partition_point(|y| *y <= v.y).saturating_sub(1);
        for (i, b) in self.blocks.iter().enumerate().skip(first) {
            let top = (offsets[i] - v.y) as f32;
            if top >= v.h {
                break;
            }
            match b {
                Block::Text(spans, size) => {
                    let size = size * z;
                    let h = (offsets[i + 1] - offsets[i]) as f32 - 10. * z;
                    if top + h >= 0. && top < v.h {
                        s.labels.push(Label {
                            rect: [x, top, w, h + 4.],
                            size,
                            spans: spans.clone(),
                            wrap: true,
                        })
                    }
                }
                Block::Image(p) => {
                    let width = w.min(p.width() as f32 * z);
                    let h = width * p.height() as f32 / p.width() as f32;
                    if top + h >= 0. && top < v.h {
                        s.pic([x, top, width, h], p.clone())
                    }
                }
                Block::Rule => {
                    s.fill([x, top, w, 1.], 0x52667c);
                }
                Block::Break => {
                    s.fill([x, top + 18. * z, w, 2.], 0x52667c);
                }
                Block::Row(cols) => {
                    let cw = w / cols.len().max(1) as f32;
                    let h = 30. * z;
                    if top + h >= 0. && top < v.h {
                        for (i, c) in cols.iter().enumerate() {
                            let a = x + i as f32 * cw;
                            s.fill([a, top, cw - 1., h], 0x262e3b);
                            s.label(
                                [a + 4., top + 2., (cw - 8.).max(1.), h],
                                16. * z,
                                vec![Span::new(c, INK)],
                            )
                        }
                    }
                }
            };
        }
        s.height = offsets.last().unwrap() + 20.;
        Ok((Kind::Document, s))
    }
}
fn name<'a>(n: Node<'a, 'a>) -> &'a str {
    n.tag_name().name()
}
fn find<'a>(n: Node<'a, 'a>, key: &str) -> Option<Node<'a, 'a>> {
    n.descendants().find(|p| name(*p) == key)
}
fn number(n: Node, key: &str) -> f32 {
    let s = attr(n, key).unwrap_or("");
    let v = s
        .trim_end_matches(char::is_alphabetic)
        .parse::<f32>()
        .unwrap_or(0.);
    v * if s.ends_with("in") {
        2.54
    } else if s.ends_with("mm") {
        0.1
    } else {
        1.
    }
}
fn content(n: Node) -> String {
    n.descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect()
}
fn font_size(n: Node, default: f32) -> f32 {
    find(n, "sz")
        .map(|s| number(s, "val") * 0.667)
        .filter(|s| *s > 0.)
        .unwrap_or(default)
        .clamp(10., 64.)
}
fn runs(n: Node, color: u32) -> Vec<Span> {
    let mut spans = vec![];
    for t in n.descendants().filter(|p| p.is_text()) {
        let run = t.ancestors().find(|p| name(*p) == "r");
        spans.push(Span {
            bold: run.is_some_and(|r| {
                find(r, "b").is_some() || find(r, "rPr").is_some_and(|p| attr(p, "b") == Some("1"))
            }),
            italic: run.is_some_and(|r| find(r, "i").is_some()),
            ..Span::new(t.text().unwrap_or(""), color)
        })
    }
    spans
}
