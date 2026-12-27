# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["pillow>=11", "reportlab>=4", "python-docx>=1.2", "openpyxl>=3.1"]
# ///
"""Generate disposable benchmark inputs, never read private files."""

import argparse
import subprocess
import wave
import zipfile
from pathlib import Path

from docx import Document
from openpyxl import Workbook
from PIL import Image, ImageDraw
from reportlab.pdfgen.canvas import Canvas

parser = argparse.ArgumentParser()
parser.add_argument("--large", action="store_true")
args = parser.parse_args()
root = Path(__file__).resolve().parent / "target"
out = root / "fixtures"
mix = out / "mixed"
mix.mkdir(exist_ok=True, parents=True)
image = Image.new("RGB", (1920, 1080), "#223344")
draw = ImageDraw.Draw(image)
for x, y, color in [
    (0, 0, "red"),
    (1440, 0, "lime"),
    (0, 810, "blue"),
    (1440, 810, "yellow"),
]:
    draw.rectangle((x, y, x + 479, y + 269), color)
draw.polygon(
    [
        (600, 540),
        (960, 120),
        (1320, 540),
        (1050, 540),
        (1050, 900),
        (870, 900),
        (870, 540),
    ],
    "white",
)
image.save(mix / "0.jpg", quality=93)
subprocess.run(
    [
        root / "ffmpeg-9.1-full_build-shared/bin/ffmpeg.exe",
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1920x1080:rate=60:duration=3",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "60",
        mix / "1.mp4",
    ],
    check=True,
)
pdf = Canvas(str(mix / "2.pdf"), pagesize=(600, 800))
for i in range(12):
    pdf.drawImage(str(mix / "0.jpg"), 20, 430, 560, 315)
    pdf.drawString(40, 390, f"Page {i + 1}")
    pdf.showPage()
pdf.save()
(mix / "3.txt").write_text("Preview 中文 😀\n" * 2000, encoding="utf-8")
doc = Document()
doc.add_heading("Preview 中文", 0)
doc.add_paragraph("Release benchmark")
doc.add_picture(str(mix / "0.jpg"))
doc.save(mix / "4.docx")
with zipfile.ZipFile(mix / "5.zip", "w") as archive:
    for name in ("0.jpg", "2.pdf", "3.txt"):
        archive.write(mix / name, "中文/" + name)
(mix / "6.obj").write_text("v 0 1 0\nv -1 -1 0\nv 1 -1 0\nf 1 2 3\n", encoding="ascii")
with wave.open(str(mix / "7.wav"), "wb") as audio:
    audio.setparams((2, 2, 48000, 0, "NONE", "NONE"))
    audio.writeframes(bytes(48000 * 4 * 3))
for n in (10000, 100000, 1000000):
    with (out / f"{n}.csv").open("w", encoding="utf-8") as file:
        for i in range(n):
            file.write(f'{i},中文,ABC {i},123.4,"hello, world"\n')
with (out / "line.txt").open("wb") as file:
    file.write(b"Hello world 0123456789 " * 500000)
for w, h in [(3840, 2160), (7680, 4320), (16000, 16000), (18000, 1200)]:
    large = image.resize((w, h), Image.Resampling.NEAREST)
    large.save(out / f"{w}.jpg", quality=93)
    if w >= 16000:
        large.save(out / f"{w}.png", compress_level=1)
    del large

if args.large:
    pdf = Canvas(str(out / "500.pdf"))
    for i in range(500):
        pdf.setPageSize((600, 800 if i % 2 == 0 else 480))
        pdf.setPageRotation(90 if i % 4 == 3 else 0)
        pdf.drawImage(str(mix / "0.jpg"), 20, 430 if i % 2 == 0 else 50, 560, 315)
        pdf.drawString(40, 400, f"Page {i + 1}")
        pdf.showPage()
    pdf.save()
    book = Workbook(write_only=True)
    sheet = book.create_sheet()
    with zipfile.ZipFile(out / "large.zip", "w") as archive:
        for i in range(100000):
            sheet.append([i, "中文 & string", i * 2, 42])
            archive.writestr(f"中文/目录/{i}.txt", "")
    book.save(out / "large.xlsx")
    chunk = (b"abcde01234" * 12 + b"1234567\n") * 8192
    for mib in (100, 1024):
        with (out / f"{mib}.log").open("wb") as file:
            for _ in range(mib):
                file.write(chunk)
