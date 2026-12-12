"""Builds the Go demo scrapbook's content (web/demo/) from the National Gallery of Art open-access sample.

Reads  <src>/sample.json     the chosen works (title, artist, date, begin year, class, medium, objectid)
       <src>/img/NNN.jpg     the picture of sample entry NNN (its position in sample.json)
       <src>/objects.csv     the NGA open-data table (accession number and credit line)
Writes <out>/nga-<objectid>.webp, <out>/demo.json (format: head of web/js/5j-demo.js) and <out>/CREDITS.md.

The grid shows the works in sample order, the same order the landing page's hero screenshots use (the showcase script
of the owner's gl-showcase folder), and its stars follow that script's rule. Entry 69 (Ginevra de' Benci) is left out: the
hero shows it being added on a phone.

NGA open-access images are CC0 (https://www.nga.gov/artworks/free-images-and-open-access). The pictures are resized to a
long side of 800 px and re-encoded as WebP; metadata (EXIF, ICC) is dropped. What the build ships of web/demo/ (the
pictures and demo.json; CREDITS.md stays out of dist) must stay under 1 MB (the demo must not be most of the
deployed app's size).

Run from the repository root (Python 3 with Pillow):
    python tools/demo-pack/pack.py --src C:/Users/halla/Projects/gl-showcase/nga
Re-running rewrites the same files (the same Pillow version gives the same bytes).
"""
import argparse, csv, io, json, os, sys
from PIL import Image, ImageCms

SKIP = 69          # added during the landing-page shots, not part of the set
TRASH = 19         # sample entry that goes into the trash ("The Economic Withdrawal")
LIBRARY = {"ko": "미술 레퍼런스", "en": "Art references", "ja": "美術資料", "zh": "美术参考"}
CLASS = {          # NGA classification -> (key, names)
    "Painting": ("painting", {"ko": "회화", "en": "Paintings", "ja": "絵画", "zh": "绘画"}),
    "Drawing": ("drawing", {"ko": "드로잉", "en": "Drawings", "ja": "ドローイング", "zh": "素描"}),
    "Print": ("print", {"ko": "판화", "en": "Prints", "ja": "版画", "zh": "版画"}),
    "Photograph": ("photograph", {"ko": "사진", "en": "Photographs", "ja": "写真", "zh": "摄影"}),
    "Sculpture": ("sculpture", {"ko": "조각", "en": "Sculpture", "ja": "彫刻", "zh": "雕塑"}),
}


def ordinal_en(n):
    if n % 100 in (11, 12, 13):
        return f"{n}th"
    return f"{n}" + {1: "st", 2: "nd", 3: "rd"}.get(n % 10, "th")


def century(n):
    return {"ko": f"{n}세기", "en": f"{ordinal_en(n)} century", "ja": f"{n}世紀", "zh": f"{n}世纪"}


def star(i):  # the showcase script's rule, by position in sample.json
    return 5 if (i * 7) % 5 == 0 else 4 if (i * 3) % 4 == 0 else 0


# Boards: sample positions. Two boards, one left to the core's grid, one laid out by hand.
BOARDS = [
    {"name": {"ko": "인물과 포즈", "en": "Figures and poses", "ja": "人物とポーズ", "zh": "人物与姿势"},
     "folders": ["painting"],
     "items": [9, 11, 15, 18, 21, 1, 2, 8]},
    {"name": {"ko": "풍경과 빛", "en": "Landscapes and light", "ja": "風景と光", "zh": "风景与光线"},
     "folders": ["painting"], "manual": True,
     "note": {"ko": "빛이 어디서 오는지 먼저 정하고,\n그림자는 그다음.", "en": "Decide where the light comes from first,\nthe shadows come after.",
              "ja": "まず光の向きを決める。\n影はそのあと。", "zh": "先定光从哪里来，\n再画影子。"},
     "items": [3, 22, 6, 20, 13, 16]},
]


def to_srgb(im):
    icc = im.info.get("icc_profile")
    if icc:
        try:
            src = ImageCms.ImageCmsProfile(io.BytesIO(icc))
            dst = ImageCms.createProfile("sRGB")
            mode = "L" if im.mode == "L" else "RGB"
            im = ImageCms.profileToProfile(im, src, dst, outputMode=mode)
        except Exception:
            pass
    if im.mode not in ("RGB", "L"):
        im = im.convert("RGB")
    return im


def encode(path, quality, long_side):
    im = Image.open(path)
    im.load()
    im = to_srgb(im)
    w, h = im.size
    s = long_side / max(w, h)
    if s < 1:
        im = im.resize((max(1, round(w * s)), max(1, round(h * s))), Image.LANCZOS)
    buf = io.BytesIO()
    im.save(buf, "WEBP", quality=quality, method=6)  # no exif, no icc: save() writes none by default
    return buf.getvalue(), im.size


def first_line(s, limit=90):
    s = s.replace("\r", "").split("\n")[0].strip()
    return s if len(s) <= limit else s[: limit - 1].rstrip() + "…"


def md(s):
    return str(s).replace("|", "\\|").replace("\n", " ").strip()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True, help="the nga folder (sample.json, img/, objects.csv)")
    ap.add_argument("--out", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "web", "demo"))
    ap.add_argument("--count", type=int, default=24)
    ap.add_argument("--quality", type=int, default=55)
    ap.add_argument("--long-side", type=int, default=800)
    ap.add_argument("--max-mb", type=float, default=1.0, help="fail when the pictures and demo.json add up to more")
    a = ap.parse_args()

    with open(os.path.join(a.src, "sample.json"), encoding="utf8") as f:
        S = json.load(f)
    sel = [i for i in range(len(S)) if i != SKIP][: a.count]
    for need in CLASS:
        if not any(S[i]["cls"] == need for i in sel):
            sys.exit("class %s is missing from the first %d entries" % (need, a.count))
    for b in BOARDS:
        for i in b["items"]:
            if i not in sel or i == TRASH:
                sys.exit("board item %d is not a live entry" % i)

    csv.field_size_limit(10 ** 9)
    want = {S[i]["objectid"] for i in sel}
    obj = {}
    with open(os.path.join(a.src, "objects.csv"), encoding="utf8", newline="") as f:
        for r in csv.DictReader(f):
            if r["objectid"] in want:
                obj[r["objectid"]] = r
    if len(obj) != len(want):
        sys.exit("objects.csv lacks %d works" % (len(want) - len(obj)))

    os.makedirs(a.out, exist_ok=True)
    for n in os.listdir(a.out):
        if n.startswith("nga-") and n.endswith((".jpg", ".webp")):
            os.remove(os.path.join(a.out, n))

    files, sizes, total = {}, {}, 0
    for i in sel:
        s = S[i]
        data, size = encode(os.path.join(a.src, "img", "%03d.jpg" % i), a.quality, a.long_side)
        name = "nga-%s.webp" % s["objectid"]
        with open(os.path.join(a.out, name), "wb") as f:
            f.write(data)
        files[i], sizes[i] = name, size
        total += len(data)
    if total > a.max_mb * 1e6:
        sys.exit("pictures add up to %.1f MB, more than %.1f: lower --quality or --count" % (total / 1e6, a.max_mb))

    # tags: one per century
    tags = {}
    tag_of = {}
    for i in sel:
        b = S[i]["begin"]
        if b.lstrip("-").isdigit() and int(b) > 0:
            n = int(b) // 100 + 1
            tags["c%d" % n] = century(n)
            tag_of[i] = "c%d" % n
    tags = dict(sorted(tags.items(), key=lambda kv: int(kv[0][1:])))

    entries = []
    for i in sel:
        s = S[i]
        o = obj[s["objectid"]]
        e = {"file": files[i], "name": s["title"], "folders": [CLASS[s["cls"]][0]]}
        if i in tag_of:
            e["tags"] = [tag_of[i]]
        if star(i):
            e["star"] = star(i)
        e["url"] = "https://www.nga.gov/collection/art-object-page.%s.html" % s["objectid"]
        e["note"] = " · ".join(x for x in (s["artist"], s["date"], first_line(s["medium"])) if x)
        if i == TRASH:
            e["trash"] = True
        entries.append(e)

    boards = []
    for b in BOARDS:
        out = {"name": b["name"], "folders": b["folders"]}
        if b.get("tags"):
            out["tags"] = b["tags"]
        if b.get("manual"):
            col_w, gap, cols = 360, 24, 3
            heights = [0] * cols
            note_h = 150
            heights[cols - 1] = note_h + gap
            items = []
            for i in b["items"]:
                w, h = sizes[i]
                c = min(range(cols), key=lambda k: heights[k])
                items.append({"file": files[i], "x": c * (col_w + gap), "y": heights[c], "w": col_w})
                heights[c] += round(h * col_w / w) + gap
            out["items"] = items
            out["notes"] = [{"text": b["note"], "x": (cols - 1) * (col_w + gap), "y": 0, "w": col_w, "size": 26}]
        else:
            out["items"] = [files[i] for i in b["items"]]
        boards.append(out)

    folders = [{"key": k, "name": n} for k, n in (CLASS[c] for c in CLASS)]
    demo = {
        "v": 1,
        "about": "The Go demo scrapbook (format at the top of web/js/5j-demo.js): works from the National Gallery of Art "
                 "open-access set (CC0, see CREDITS.md). Generated by tools/demo-pack/pack.py; edit that, not this file.",
        "library": LIBRARY,
        "tags": tags,
        "folders": folders,
        "entries": entries,
        "boards": boards,
    }
    with open(os.path.join(a.out, "demo.json"), "w", encoding="utf8", newline="\n") as f:
        json.dump(demo, f, ensure_ascii=False, indent=1)
        f.write("\n")
    shipped = total + os.path.getsize(os.path.join(a.out, "demo.json"))
    if shipped > a.max_mb * 1e6:
        sys.exit("the demo adds up to %.2f MB with demo.json, more than %.2f: lower --quality, --long-side or --count" % (shipped / 1e6, a.max_mb))

    lines = [
        "# Demo scrapbook: credits",
        "",
        "The pictures of the Go demo (`/?demo`) are works from the National Gallery of Art, Washington, "
        "[Open Access](https://www.nga.gov/artworks/free-images-and-open-access) images. NGA releases them under "
        "[CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) (public domain dedication); credit is not required, "
        "and is given here anyway. Metadata (title, artist, date, accession number, credit line) is from NGA's open data "
        "(`objects.csv`, [github.com/NationalGalleryOfArt/opendata](https://github.com/NationalGalleryOfArt/opendata)).",
        "",
        "Each picture was resized to a long side of at most %d px and saved as WebP (quality %d, metadata removed) by "
        "`tools/demo-pack/pack.py`. The set has %d works (%.2f MB)." % (a.long_side, a.quality, len(sel), total / 1e6),
        "",
        "| File | Title | Artist | Date | Accession no. | Credit line | NGA page |",
        "|---|---|---|---|---|---|---|",
    ]
    for i in sel:
        s, o = S[i], obj[S[i]["objectid"]]
        lines.append("| %s | %s | %s | %s | %s | %s | [%s](https://www.nga.gov/collection/art-object-page.%s.html) |" % (
            files[i], md(s["title"]), md(s["artist"]), md(s["date"]), md(o["accessionnum"]), md(o["creditline"]), s["objectid"], s["objectid"]))
    lines.append("")
    with open(os.path.join(a.out, "CREDITS.md"), "w", encoding="utf8", newline="\n") as f:
        f.write("\n".join(lines))

    print("%d pictures, %.2f MB, largest %.0f KB" % (len(sel), total / 1e6, max(os.path.getsize(os.path.join(a.out, f)) for f in files.values()) / 1e3))


if __name__ == "__main__":
    main()
