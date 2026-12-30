# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["reportlab>=4", "python-docx>=1.2", "openpyxl>=3.1", "python-pptx>=1"]
# ///
"""Generate twelve small, ordered, local-only Quest preview samples."""

raise SystemExit("Quest fixtures retired. Use task fixtures:xr-media for a read-only inventory.")


import shutil
import sys
import zipfile
from pathlib import Path
from struct import pack
from zlib import crc32

from docx import Document
from openpyxl import Workbook
from pptx import Presentation
from pptx.dml.color import RGBColor
from pptx.enum.shapes import MSO_SHAPE
from pptx.util import Inches, Pt
from reportlab.pdfgen.canvas import Canvas


def rar(path, names):
    # Stored RAR 4 records. No external archiver is needed for this fixture.
    def header(kind, flags, fields=b""):
        block = pack("<BHH", kind, flags, 7 + len(fields)) + fields
        return pack("<H", crc32(block) & 0xFFFF) + block

    with path.open("wb") as f:
        f.write(b"Rar!\x1a\x07\x00" + header(0x73, 0, bytes(6)))
        for name in names:
            content = name.encode()
            size = len(content)
            fields = pack(
                "<IIBIIBBHI",
                size,
                size,
                2,
                crc32(content),
                0x50210000,
                20,
                48,
                size,
                32,
            )
            f.write(header(0x74, 0x8000, fields + content) + content)
        f.write(header(0x7B, 0x4000))


def generate(out):
    out.mkdir(parents=True, exist_ok=True)
    src = Path(__file__).resolve().parent
    image = src.parent / "target/fixtures/mixed/0.jpg"
    if not image.exists():
        image = src / "sun.png"
    picture = out / ("01-image" + image.suffix)
    shutil.copyfile(image, picture)
    lines = [
        f"Day {day:02}     North ridge     {1200 + 45 * day} m     07:{day:02} UTC"
        for day in range(1, 21)
    ]
    (out / "02-notes.txt").write_text(
        "FIELD NOTES   /   NORTH RIDGE\n\n" + "\n".join(lines)
    )
    (out / "03-scene.rs").write_bytes((src.parent / "src/scene.rs").read_bytes())
    (out / "04-guide.md").write_text(
        f"# Trail guide\n\n**North ridge** via the *upper lake*\n\n![Route]({picture.name})\n"
    )
    pdf = Canvas(str(out / "05-map.pdf"), pagesize=(600, 450))
    pdf.setFillColorRGB(0.15, 0.3, 0.8)
    pdf.rect(0, 225, 600, 225, fill=1, stroke=0)
    pdf.setFillColorRGB(1, 0.7, 0)
    pdf.circle(300, 225, 95, fill=1, stroke=0)
    pdf.setFillColorRGB(0.1, 0.2, 0.3)
    pdf.setFont("Helvetica-Bold", 42)
    pdf.drawCentredString(300, 54, "DAYBREAK   /   PDF")
    pdf.save()

    doc = Document()
    doc.add_heading("The climbing party", level=1)
    doc.add_paragraph("Eastward view from the summit at sunrise.")
    doc.add_picture(str(src / "peaks.png"))
    doc.save(out / "06-report.docx")

    book = Workbook()
    book.active.append(["Day", "Route", "Start", "Finish", "Distance", "Elevation"])
    for i in range(1, 21):
        book.active.append(
            [i, "Lakeside", "07:00", "15:00", f"{i + 3} km", f"{i * 65} m"]
        )
    book.save(out / "07-stages.xlsx")

    deck = Presentation()
    slide = deck.slides.add_slide(deck.slide_layouts[6])
    title = slide.shapes.add_textbox(Inches(1), Inches(1), Inches(8), Inches(1))
    p = title.text_frame.paragraphs[0]
    p.text, p.font.size = "Elevation   /   PPTX", Pt(42)
    for i, color in enumerate(("137F85", "DB5946", "FBAD28")):
        shape = slide.shapes.add_shape(
            MSO_SHAPE.RECTANGLE,
            Inches(1 + i * 3),
            Inches(5 - i),
            Inches(2),
            Inches(1 + i),
        )
        shape.fill.solid()
        shape.fill.fore_color.rgb = RGBColor.from_string(color)
    deck.save(out / "08-climb.pptx")
    with zipfile.ZipFile(out / "09-archive.zip", "w") as z:
        for i in range(1, 17):
            z.writestr(f"ZIP day {i:02} - route and distance.txt", lines[i - 1])
    rar(out / "10-archive.rar", [f"RAR - ascent {i:02}.txt" for i in range(1, 9)])
    with zipfile.ZipFile(out / "11-moon.cbz", "w") as z:
        z.write(src / "moon.png", "01.png")
        z.write(src / "sail.png", "02.png")
    (out / "12-peak.obj").write_text(
        "v 0 1 0\nv -1 -1 0\nv 1 -1 0\nv 0 -1 1\nf 1 2 4\nf 1 4 3\nf 1 3 2\nf 2 3 4\n"
    )


if __name__ == "__main__":
    generate(Path(sys.argv[1]))
