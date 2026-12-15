import argparse
import json
import math
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F

FEAT_NAMES = [
    "elapsed_s/110",
    "rem_s/110",
    "ratio_excess",
    "init_ratio_excess",
    "progress_frac",
    "stall_s/110",
    "vel_10s",
    "log_min_loss/15",
    "util_eff",
    "solidity",
    "tile_ratio_excess",
    "log_pieces/7",
]


def extract_features(r: dict) -> list[float]:
    ratio = float(r["ratio"])
    init_ratio = float(r["init_ratio"])
    denom = max(init_ratio - 1.0, 1e-3)
    return [
        float(r["elapsed_s"]) / 110.0,
        float(r["rem_s"]) / 110.0,
        min(max(ratio - 1.0, 0.0), 0.5),
        min(max(init_ratio - 1.0, 0.0), 0.5),
        min(max((init_ratio - ratio) / denom, 0.0), 1.0),
        float(r["stall_s"]) / 110.0,
        min(max(float(r["vel_10s"]), 0.0), 0.2),
        math.log(max(float(r["min_loss"]), 0.0) + 1.0) / 15.0,
        float(r["util_eff"]),
        float(r["solidity"]),
        min(max(float(r["tile_ratio"]) - 1.0, -0.1), 0.5),
        math.log(max(float(r["total_pieces"]), 1.0)) / 7.0,
    ]


def is_eligible(r: dict) -> bool:
    return float(r["elapsed_s"]) >= 4.0


def passes_guardrail(r: dict) -> bool:
    return (
        float(r["elapsed_s"]) >= 14.0
        and float(r["stall_s"]) >= 8.0
        and float(r["ratio"]) > 1.012
    )


def load_episodes(path: Path) -> list[dict]:
    episodes: list[dict] = []
    active: dict[tuple, dict] = {}
    with path.open("r", encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            r = json.loads(line)
            key = (
                int(r["pid"]),
                int(r["n_try"]),
                int(r["total_pieces"]),
                round(float(r["init_ratio"]), 5),
                round(float(r["util_eff"]), 5),
                round(float(r["solidity"]), 5),
            )
            ep = active.get(key)
            if ep is not None and ep["samples"] and float(r["elapsed_s"]) < ep["samples"][-1]["elapsed_s"] - 1.0:
                episodes.append(ep)
                ep = None
            if ep is None:
                ep = {"solved": bool(r["solved"]), "solve_elapsed_s": float(r["solve_elapsed_s"]), "samples": []}
                active[key] = ep
            ep["samples"].append(r)
            ep["solved"] = bool(r["solved"])
            ep["solve_elapsed_s"] = max(ep["solve_elapsed_s"], float(r["solve_elapsed_s"]))
    episodes.extend(active.values())
    for ep in episodes:
        ep["samples"].sort(key=lambda s: float(s["elapsed_s"]))
    return episodes


def fit_asymmetric_logreg(
    x: np.ndarray, y: np.ndarray, pos_weight: float = 20.0, l2: float = 1e-2
) -> tuple[np.ndarray, float]:
    mean = x.mean(axis=0)
    std = np.maximum(x.std(axis=0), 1e-4)
    xs = torch.tensor((x - mean) / std, dtype=torch.float64)
    yt = torch.tensor(y, dtype=torch.float64)
    pw = torch.where(yt > 0.5, torch.tensor(pos_weight, dtype=torch.float64), torch.tensor(1.0, dtype=torch.float64))

    w = torch.zeros(x.shape[1], dtype=torch.float64, requires_grad=True)
    b = torch.zeros(1, dtype=torch.float64, requires_grad=True)
    opt = torch.optim.LBFGS([w, b], lr=0.8, max_iter=80, line_search_fn="strong_wolfe")

    def closure():
        opt.zero_grad()
        logits = xs @ w + b
        loss = (F.binary_cross_entropy_with_logits(logits, yt, reduction="none") * pw).mean()
        loss = loss + 0.5 * l2 * (w * w).sum()
        loss.backward()
        return loss

    for _ in range(5):
        opt.step(closure)

    w_np = w.detach().numpy()
    b_np = float(b.detach().item())
    raw_w = w_np / std
    raw_b = b_np - float(np.sum((mean / std) * w_np))
    return raw_w, raw_b


def predict_prob(x: np.ndarray, w: np.ndarray, b: float) -> np.ndarray:
    z = np.clip(x @ w + b, -40.0, 40.0)
    return 1.0 / (1.0 + np.exp(-z))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", type=Path, required=True)
    ap.add_argument("--pos-weight", type=float, default=20.0)
    ap.add_argument("--l2", type=float, default=1.0)
    args = ap.parse_args()

    episodes = load_episodes(args.data)
    pos_eps = sum(1 for e in episodes if e["solved"])
    neg_eps = len(episodes) - pos_eps
    total_samples = sum(len(e["samples"]) for e in episodes)
    print(f"[PA2] episodes={len(episodes)} (solved={pos_eps}, failed={neg_eps}) total_samples={total_samples}")

    ep_feats = []
    for ei, ep in enumerate(episodes):
        xs = np.array([extract_features(s) for s in ep["samples"]], dtype=np.float64)
        elig = np.array([is_eligible(s) for s in ep["samples"]], dtype=bool)
        guard = np.array([passes_guardrail(s) for s in ep["samples"]], dtype=bool)
        el_t = np.array([float(s["elapsed_s"]) for s in ep["samples"]], dtype=np.float64)
        ep_feats.append((ei, ep["solved"], ep["solve_elapsed_s"], xs, elig, guard, el_t))

    n_folds = min(5, max(2, pos_eps))
    oof_probs: dict[int, np.ndarray] = {}
    for fold in range(n_folds):
        tr_x, tr_y = [], []
        val_items = []
        for ei, solved, _, xs, elig, _, _ in ep_feats:
            if ei % n_folds == fold:
                val_items.append((ei, xs))
            elif elig.any():
                tr_x.append(xs[elig])
                tr_y.append(np.full(int(elig.sum()), 1.0 if solved else 0.0, dtype=np.float64))
        x_tr = np.concatenate(tr_x, axis=0)
        y_tr = np.concatenate(tr_y, axis=0)
        fw, fb = fit_asymmetric_logreg(x_tr, y_tr, pos_weight=args.pos_weight, l2=args.l2)
        for ei, xs in val_items:
            oof_probs[ei] = predict_prob(xs, fw, fb)

    total_fail_t = sum(ep["solve_elapsed_s"] for ep in episodes if not ep["solved"])
    tau_zero_loss = 0.0
    best_saved_s = 0.0
    for tau in np.concatenate([np.geomspace(1e-4, 0.05, 80), np.linspace(0.05, 0.98, 250)]):
        false_bails = 0
        saved_s = 0.0
        for ei, solved, end_t, _, _, guard, el_t in ep_feats:
            probs = oof_probs[ei]
            bail_idx = None
            for i in range(len(probs)):
                if guard[i] and probs[i] < tau:
                    bail_idx = i
                    break
            if solved and bail_idx is not None:
                false_bails += 1
                break
            if not solved and bail_idx is not None:
                saved_s += max(0.0, end_t - float(el_t[bail_idx]))
        if false_bails == 0 and saved_s >= best_saved_s:
            tau_zero_loss = float(tau)
            best_saved_s = saved_s

    tau_safe = 0.70 * tau_zero_loss
    safe_saved_s = 0.0
    safe_false_bails = 0
    for ei, solved, end_t, _, _, guard, el_t in ep_feats:
        probs = oof_probs[ei]
        bail_idx = next((i for i in range(len(probs)) if guard[i] and probs[i] < tau_safe), None)
        if solved and bail_idx is not None:
            safe_false_bails += 1
        elif not solved and bail_idx is not None:
            safe_saved_s += max(0.0, end_t - float(el_t[bail_idx]))

    pct_zero = (100.0 * best_saved_s / total_fail_t) if total_fail_t > 0 else 0.0
    pct_safe = (100.0 * safe_saved_s / total_fail_t) if total_fail_t > 0 else 0.0
    print(
        f"[PA2-OOF] total_fail_t={total_fail_t:.1f}s | tau_zero_loss={tau_zero_loss:.4f} "
        f"(saved={best_saved_s:.1f}s / {pct_zero:.1f}%) | tau_safe={tau_safe:.4f} "
        f"(false_bails={safe_false_bails}, saved={safe_saved_s:.1f}s / {pct_safe:.1f}%)"
    )

    all_x = np.concatenate([xs[elig] for _, _, _, xs, elig, _, _ in ep_feats if elig.any()], axis=0)
    all_y = np.concatenate(
        [np.full(int(elig.sum()), 1.0 if solved else 0.0) for _, solved, _, _, elig, _, _ in ep_feats if elig.any()],
        axis=0,
    )
    full_w, full_b = fit_asymmetric_logreg(all_x, all_y, pos_weight=args.pos_weight, l2=args.l2)

    print("\n// Copy-paste into src/solver/gls.rs:")
    print(f"const PA2_TAU: f32 = {tau_safe:.6}_f32;")
    print(f"const PA2_B: f32 = {full_b:.6}_f32;")
    print("const PA2_W: [f32; 12] = [")
    for name, val in zip(FEAT_NAMES, full_w):
        print(f"    {val:.6}_f32, // {name}")
    print("];")


if __name__ == "__main__":
    main()
