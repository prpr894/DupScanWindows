"""Reproducible Windows fixtures. Only writes under this script's .sandbox_testdata."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
CONFIG = HERE.parent / "src-tauri" / "tauri.conf.json"
if (
    HERE.name != ".sandbox_testdata"
    or not CONFIG.is_file()
    or json.loads(CONFIG.read_text(encoding="utf-8")).get("identifier") != "com.dupscan.desktop"
):
    raise SystemExit("Refusing to create fixtures outside DupScan/.sandbox_testdata")


def dest(relative):
    path = HERE / relative
    if not path.resolve().is_relative_to(HERE):
        raise ValueError("Fixture path escaped sandbox")
    if os.name == "nt":
        path = Path("\\\\?\\" + str(path))
    path.parent.mkdir(exist_ok=True, parents=True)
    if path.is_file() and path.stat().st_nlink > 1:
        raise RuntimeError(f"Refusing to overwrite a hard link: {path}")
    return path


def put(relative, data):
    path = dest(relative)
    path.write_bytes(data)
    return path


def exact():
    pair = "重复文件与特殊字符 🗂".encode()
    put("cases/exact/甲/样本 [1] #&.txt", pair)
    put("cases/exact/乙/renamed.bin", pair)
    deep = "/".join(["长路径目录0123456789" + str(i) for i in range(20)])
    put(f"cases/exact/{deep}/深处.txt", pair)
    put("cases/exact/empty.log", b"")
    put("cases/exact/unique.zz", b"unique")
    for name in ["node_modules", "Windows", ".git", "System Volume Information", "$RECYCLE.BIN"]:
        put(f"cases/exact/{name}/ignored.txt", pair)
    size = 12 * 1024 * 1024 + 13
    data = bytearray(random.Random(42).randbytes(size))
    put("cases/exact/甲/large.bin", data)
    put("cases/exact/乙/copy.dat", data)
    data[size // 2] ^= 1
    put("cases/exact/center-change.bin", data)
    data[size // 2] ^= 1
    data[size // 4] ^= 1
    put("cases/exact/hidden-change.bin", data)
    print("Exact fixtures ready")


def pictures():
    from PIL import Image, ImageDraw, ImageEnhance
    for group in range(2):
        img = Image.new("RGB", (640, 420), (237, 243, 255))
        draw = ImageDraw.Draw(img)
        rng = random.Random(group + 746)
        for i in range(110):
            x, y = rng.randrange(640), rng.randrange(420)
            shape = [x - 50, y - 25, x + rng.randint(0, 120), y + rng.randint(0, 70)]
            col = tuple(rng.randint(20, 240) for _ in range(3))
            (draw.ellipse if i % 2 else draw.rectangle)(shape, fill=col)
        def save(name, frame, **kwargs):
            frame.save(dest(f"cases/media/{group}-{name}"), **kwargs)
        save("original.png", img)
        save("resized.bmp", img.resize((320, 210)))
        save("compressed.jpg", ImageEnhance.Color(img).enhance(0.88), quality=76)
        save("color.webp", ImageEnhance.Brightness(img).enhance(0.97), quality=82)
        save("first.gif", img, save_all=True, append_images=[Image.new("RGB", img.size, "black")])
    unrelated = Image.new("RGB", (256, 256), "white")
    draw = ImageDraw.Draw(unrelated)
    for i in range(6):
        draw.arc((15*i, 15*i, 256-15*i, 256-15*i), 40, 320, fill="black", width=8)
    unrelated.save(dest("cases/media/unrelated.png"))
    put("cases/media/corrupt.jpg", b"bad image data\xff\xfc")
    print("Picture fixtures ready")


def texts():
    rng = random.Random(90)
    alphabet = "子丑寅卯辰巳午未申酉戌亥甲乙丙丁"
    text = "".join("".join(rng.choices(alphabet, k=79)) + "\n" for _ in range(80))
    edited = "".join("改" if i % 20 == 4 else c for i, c in enumerate(text))
    assert sum(x != y for x, y in zip(text, edited)) / len(text) == 0.05
    put("cases/media/a-normal.txt", text.encode())
    put("cases/media/b-crlf.md", text.replace("\n", "\r\n").encode())
    put("cases/media/c-system.log", text.encode("gbk"))
    put("cases/media/d-edited.rs", edited.encode())
    put("cases/media/unrelated.py", ("print('hello world')\n" * 300).encode())
    print("Text fixtures ready")


def videos():
    exe = shutil.which("ffmpeg")
    if not exe:
        try:
            import imageio_ffmpeg
            exe = imageio_ffmpeg.get_ffmpeg_exe()
        except (ImportError, RuntimeError):
            print("FFmpeg missing, video fixtures not generated")
            return
    local = dest("bin/ffmpeg.exe")
    if Path(exe).resolve() != local.resolve():
        shutil.copyfile(exe, local)
    def run(args, name):
        subprocess.run([local, "-nostdin", "-y", "-loglevel", "error", *args, "-an", "-threads", "2",
                        "-vcodec", "mpeg4", "-q:v", "3", dest("cases/video/" + name)], check=True)
    run(["-f", "lavfi", "-i", "testsrc2=size=480x320:rate=20:duration=4"], "original.mp4")
    run(["-i", dest("cases/video/original.mp4"), "-vf", "scale=320:212"], "resized.mp4")
    run(["-f", "lavfi", "-i", "smptebars=size=480x320:rate=20:duration=4"], "other.mp4")
    put("cases/video/bad.mkv", b"invalid video")
    print("Video fixtures ready")


def bench():
    # L0 2800 -> L1 2000 -> L2 1400 -> L3 1200. Exactly 600 pairs.
    for i in range(800):
        put(f"bench/unique/{i}.bin", b"U" * (2048 + i))
    filler = random.Random(84).randbytes(524288 - 32)
    for i in range(1300):
        data = hashlib.sha256(f"file-{i}".encode()).digest() + filler
        if i < 600:
            put(f"bench/misc/{i}.dat", data)
        elif i < 700:
            put(f"bench/sparse-a/{i}.dat", data)
            alt = bytearray(data)
            alt[130000] ^= 1
            put(f"bench/sparse-b/{i}.dat", alt)
        else:
            put(f"bench/a/{i}.bin", data)
            put(f"bench/b/{i}-copy.bin", data)
    print("Benchmark ready, 2800 files")


def many():
    for i in range(10020):
        data = f"virtual list test {i:08}".encode()
        put(f"stress/alpha/{i:05}.txt", data)
        put(f"stress/beta/{i:05}-copy.txt", data)
    print("Virtualization fixtures ready, 10020 pairs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("sets", nargs="*", choices=["cases", "video", "bench", "many", "all"])
    selected = parser.parse_args().sets or ["cases"]
    if "cases" in selected or "all" in selected:
        exact()
        pictures()
        texts()
    for name, fn in [("video", videos), ("bench", bench), ("many", many)]:
        if name in selected or "all" in selected:
            fn()
