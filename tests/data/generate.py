"""Makes the files in this directory, with pypdf 6 and Pillow 12:

    python3 tests/data/generate.py
"""

from io import BytesIO
from pathlib import Path

from PIL import Image, ImageDraw
from pypdf import PdfWriter
from pypdf.generic import DecodedStreamObject, DictionaryObject, NameObject

HERE = Path(__file__).parent


def encrypted():
    for name in ["RC4-40", "RC4-128", "AES-128", "AES-256-R5", "AES-256"]:
        writer = PdfWriter()
        page = writer.add_blank_page(200, 100)
        content = DecodedStreamObject()
        content.set_data(b"BT /F 12 Tf 10 50 Td (Moonforge) Tj ET")
        page[NameObject("/Contents")] = writer._add_object(content)
        font = {"/Type": "/Font", "/Subtype": "/Type1", "/BaseFont": "/Helvetica"}
        font = DictionaryObject({NameObject(k): NameObject(v) for k, v in font.items()})
        page[NameObject("/Resources")] = DictionaryObject(
            {NameObject("/Font"): DictionaryObject({NameObject("/F"): font})}
        )
        writer.add_metadata({"/Title": "Whiplash"})
        for user in ["", "calypso"]:
            writer.encrypt(user, "owner", algorithm=name)
            kind = "user" if user else "open"
            writer.write(HERE / f"{name.lower()}-{kind}.pdf")


def fax():
    # Pillow stores white as what is black for fax machines.
    image = Image.new("1", (100, 40), 1)
    draw = ImageDraw.Draw(image)
    draw.ellipse((5, 3, 60, 36), fill=0)
    draw.rectangle((30, 10, 90, 20), fill=1)
    draw.line((0, 39, 99, 0), fill=0)
    (HERE / "fax.raw").write_bytes(image.tobytes())
    for name, options in [("group4", {}), ("group3", {}), ("group3-2d", {292: 1})]:
        file = BytesIO()
        compression = name.split("-")[0]
        image.save(file, "TIFF", compression=compression, tiffinfo={278: 40, **options})
        tags = Image.open(file).tag_v2
        start, size = tags[273][0], tags[279][0]
        (HERE / f"fax.{name}").write_bytes(file.getvalue()[start : start + size])


encrypted()
fax()
