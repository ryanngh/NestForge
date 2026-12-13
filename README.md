# NestForge — 2D Irregular Nesting Solver (IT Hackathon 2026)

Bộ giải tối ưu sắp xếp 2D không đều (**2D Irregular Nesting**) viết bằng Rust trên Collision Detection Engine `jagua-rs = "=2.0.0"` (`0 WA` qua hậu kiểm `CheckerF64`).

---

## 1. Build Rust (Windows & MacBook)

Yêu cầu: đã cài [Rust](https://rustup.rs/) (`cargo` / `rustc`).

### Windows (PowerShell)
```powershell
cargo build --release
```
File chạy: `.\target\release\nestforge.exe`

### MacBook (Apple Silicon M1–M5) / Linux
```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release
```
File chạy: `./target/release/nestforge`

---

## 2. Bốc Random `<K>` File Từ `train/`

Thay `<K>` bằng số file muốn test (ví dụ `30` hoặc `100`):

### Windows (PowerShell)
```powershell
New-Item -ItemType Directory -Force -Path in_rand, out_rand | Out-Null
Get-ChildItem train\*.json | Get-Random -Count <K> | Copy-Item -Destination in_rand\
```
*(Muốn cố định bộ random để đối chiếu giữa 2 máy: thêm `-SetSeed 42` sau `Get-Random -Count <K>`.)*

### MacBook / Linux
```bash
mkdir -p in_rand out_rand
python3 -c "import glob, random, shutil; random.seed(42); [shutil.copy(f, 'in_rand/') for f in random.sample(sorted(glob.glob('train/*.json')), <K>)]"
```

---

## 3. Hướng dẫn Chạy (Set `--time`, `--threads`, Xuất cả JSON & CSV)

> **Gợi ý chọn tham số:**
> - `--time`: thời gian tối đa mỗi file (thi thật: `110`, test nhanh: `30`).
> - `--threads`: **Windows 8C/16T** dùng `16`; **MacBook M5 10-core** dùng `10` (đúng số nhân vật lý).

### 3.1. Chạy 1 file → xuất JSON vào folder
```powershell
# Windows
.\target\release\nestforge.exe train\set_000294.json out_rand\set_000294.json --time 110 --threads 16
```
```bash
# MacBook
./target/release/nestforge train/set_000294.json out_rand/set_000294.json --time 110 --threads 10
```

### 3.2. Chạy cả folder → tự động xuất cả JSON lẫn `results.csv` vào trong `out_rand/`
Chạy `batch <IN_DIR> <OUT_DIR>` sẽ tự động xuất **cùng lúc**:
1. Toàn bộ file nghiệm **`.json`** vào thư mục `<OUT_DIR>/`
2. File **`<OUT_DIR>/results.csv`** (ví dụ `out_rand/results.csv`, có thể đổi bằng `--out-csv <đường_dẫn.csv>`) chuẩn 15 cột (3 cột mốc thời gian tự đổi theo `--time`, mặc định với `--time 110` là `n_20s, n_60s, n_110s`; với `--time 30` là `n_6s, n_18s, n_30s`): `file, n_types, pieces_per_set, n_ub, n_ub_eff, n_lbf, n_<20%T>s, n_<60%T>s, n_<T>s, best_time_s, total_time_s, wa_mm2, util_pct, min_gap_mm, checker_ok`

#### Windows (PowerShell)
```powershell
# Chạy tuần tự từng file (mỗi file ăn full 16 luồng — giống thi thật)
.\target\release\nestforge.exe batch in_rand out_rand --time 110 --threads 16

# Hoặc chạy song song 4 file cùng lúc cho nhanh
.\target\release\nestforge.exe batch in_rand out_rand --time 110 --threads 4 --jobs 4
```

#### MacBook (M5 10-core) / Linux
```bash
# Chạy tuần tự từng file (full 10 nhân — giống thi thật)
./target/release/nestforge batch in_rand out_rand --time 110 --threads 10

# Hoặc chạy song song 2 file cùng lúc cho nhanh
./target/release/nestforge batch in_rand out_rand --time 110 --threads 5 --jobs 2
```
*(Có thể thêm `--out-csv <tên.csv>` để đổi tên file CSV, hoặc `--out-md <tên.md>` nếu muốn xuất thêm bảng Markdown.)*

---

## 4. Hậu kiểm Output JSON (`verify`)
```powershell
# Kiểm tra 1 file
.\target\release\nestforge.exe verify in_rand\set_000294.json out_rand\set_000294.json
```
