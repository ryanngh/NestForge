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

Thay `<K>` bằng số file bạn muốn test (ví dụ `30` hoặc `100`):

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

## 3. Hướng dẫn Chạy (Set `--time`, `--threads`, Input/Output JSON & CSV)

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

### 3.2. Chạy cả folder Input JSON → xuất toàn bộ Output JSON vào folder đích
```powershell
# Windows (tuần tự từng file, mỗi file ăn full 16 luồng)
.\target\release\nestforge.exe batch in_rand out_rand --time 110 --threads 16

# Windows (chạy song song 4 file cùng lúc cho nhanh)
.\target\release\nestforge.exe batch in_rand out_rand --time 110 --threads 4 --jobs 4
```
```bash
# MacBook (tuần tự từng file, full 10 nhân)
./target/release/nestforge batch in_rand out_rand --time 110 --threads 10

# MacBook (song song 2 file, mỗi file 5 nhân)
./target/release/nestforge batch in_rand out_rand --time 110 --threads 5 --jobs 2
```

### 3.3. Chạy & xuất file CSV chuẩn 15 cột
File CSV xuất ra có đầy đủ 15 cột:
`file, n_types, pieces_per_set, n_ub, n_ub_eff, n_lbf, n_20s, n_60s, n_110s, best_time_s, total_time_s, wa_mm2, util_pct, min_gap_mm, checker_ok`

#### Windows (PowerShell)
```powershell
# 1. Tạo manifest từ folder in_rand
@{ files = (Get-ChildItem in_rand\*.json | Sort-Object Name | Select-Object -ExpandProperty Name) } | ConvertTo-Json | Set-Content manifest_rand.json

# 2. Chạy và xuất CSV (+ Markdown)
.\target\release\nestforge.exe --benchmark manifest_rand.json --dataset in_rand --out-csv results.csv --out-md results.md --time 110 --threads 16 --jobs 1
```

#### MacBook / Linux
```bash
# 1. Tạo manifest từ folder in_rand
python3 -c "import glob, json, os; json.dump({'files': sorted(os.path.basename(p) for p in glob.glob('in_rand/*.json'))}, open('manifest_rand.json','w'))"

# 2. Chạy và xuất CSV (+ Markdown)
./target/release/nestforge --benchmark manifest_rand.json --dataset in_rand --out-csv results.csv --out-md results.md --time 110 --threads 10 --jobs 1
```
*(Muốn chạy song song nhanh hơn trong `--benchmark`, đổi `--threads 16 --jobs 1` thành `--threads 4 --jobs 4` trên Windows, hoặc `--threads 5 --jobs 2` trên MacBook.)*

---

## 4. Hậu kiểm Output JSON (`verify`)
```powershell
# Kiểm tra 1 file
.\target\release\nestforge.exe verify in_rand\set_000294.json out_rand\set_000294.json
```
