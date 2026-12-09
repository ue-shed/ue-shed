"""Generic Phase 1 workflow benchmark harness for UE Shed's native UAsset reader.

Measures cold/warm Project Index builds (warm-OS-cache fair rebuilds), cold single-shot
and warm session queries, multi-package filtered scans, single-package inspection
(native time excluding Python JSON parsing), and optional TS CLI startup overhead.
Keeps all project-specific paths and outputs outside the repository.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shlex
import shutil
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

CONTRACT = {"name": "uasset-io", "version": {"major": 1, "minor": 27}}
DEFAULT_LIMITS = {
    "maximumOutputBytes": 256 * 1024 * 1024,
    "timeoutMs": 600_000,
}


def summarize_samples(samples_ms: list[float]) -> dict[str, Any]:
    ordered = sorted(samples_ms)
    n = len(ordered)
    if n == 0:
        return {"runs": 0, "min_ms": None, "p50_ms": None, "mean_ms": None, "max_ms": None}
    return {
        "runs": n,
        "min_ms": round(ordered[0], 3),
        "p50_ms": round(statistics.median(ordered), 3),
        "mean_ms": round(statistics.mean(ordered), 3),
        "max_ms": round(ordered[-1], 3),
        "samples_ms": [round(x, 3) for x in samples_ms],
    }


def sha256_json(value: Any) -> str:
    payload = json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()
    return hashlib.sha256(payload).hexdigest()


class ProtocolSession:
    def __init__(self, executable: Path, timeout_s: float = 600.0) -> None:
        self.executable = executable.resolve()
        self.timeout_s = timeout_s
        self.req_id = 0
        flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        self.proc = subprocess.Popen(
            [str(self.executable), "protocol-session"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            creationflags=flags,
        )

    def call(
        self, operation: dict[str, Any], limits: dict[str, Any] | None = None
    ) -> tuple[float, list[dict[str, Any]], int]:
        """Execute one protocol request. Times pure native IO (excluding Python json.loads)."""
        assert self.proc.stdin is not None and self.proc.stdout is not None
        self.req_id += 1
        req = {
            "contract": CONTRACT,
            "requestId": f"bench-{self.req_id}",
            "limits": limits or DEFAULT_LIMITS,
            "operation": operation,
        }
        line_bytes = (json.dumps(req, separators=(",", ":")) + "\n").encode("utf-8")
        watchdog = threading.Timer(self.timeout_s, self.proc.kill)
        watchdog.start()
        raw_lines: list[bytes] = []
        total_bytes = 0
        started = time.perf_counter()
        try:
            self.proc.stdin.write(line_bytes)
            self.proc.stdin.flush()
            while True:
                raw = self.proc.stdout.readline()
                if not raw:
                    stderr_text = ""
                    if self.proc.stderr is not None:
                        stderr_text = self.proc.stderr.read().decode("utf-8", errors="replace")
                    raise RuntimeError(f"uasset protocol-session terminated early: {stderr_text}")
                raw_lines.append(raw)
                total_bytes += len(raw)
                # Fast byte-level terminal check to avoid charging Python JSON parse to native time
                if b'"kind":"completed"' in raw or b'"kind":"failed"' in raw:
                    break
        finally:
            elapsed_ms = (time.perf_counter() - started) * 1000.0
            watchdog.cancel()

        results: list[dict[str, Any]] = []
        for raw in raw_lines:
            event = json.loads(raw)
            kind = event.get("kind")
            if kind == "result":
                results.append(event["result"])
            elif kind == "failed":
                raise RuntimeError(f"protocol operation failed: {json.dumps(event)}")
        return elapsed_ms, results, total_bytes

    def close(self) -> None:
        if self.proc.stdin is not None and not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def run_cold_protocol(
    executable: Path,
    operation: dict[str, Any],
    limits: dict[str, Any] | None = None,
    timeout_s: float = 600.0,
) -> tuple[float, list[dict[str, Any]], int]:
    """Run a single-shot `uasset protocol` invocation (includes process startup + index open)."""
    req = {
        "contract": CONTRACT,
        "requestId": "cold-protocol",
        "limits": limits or DEFAULT_LIMITS,
        "operation": operation,
    }
    payload = (json.dumps(req, separators=(",", ":")) + "\n").encode("utf-8")
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    started = time.perf_counter()
    proc = subprocess.run(
        [str(executable.resolve()), "protocol"],
        input=payload,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout_s,
        creationflags=flags,
    )
    elapsed_ms = (time.perf_counter() - started) * 1000.0
    if proc.returncode != 0:
        err = proc.stderr.decode("utf-8", errors="replace")
        raise RuntimeError(f"cold uasset protocol failed (rc={proc.returncode}): {err}")
    results: list[dict[str, Any]] = []
    for raw in proc.stdout.splitlines():
        if not raw.strip():
            continue
        event = json.loads(raw)
        if event.get("kind") == "result":
            results.append(event["result"])
        elif event.get("kind") == "failed":
            raise RuntimeError(f"cold protocol operation failed: {json.dumps(event)}")
    return elapsed_ms, results, len(proc.stdout)


def run_cold_command(
    args: list[str],
    timeout_s: float = 300.0,
    env: dict[str, str] | None = None,
) -> tuple[float, int, bytes, str]:
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    started = time.perf_counter()
    proc = subprocess.run(
        args,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout_s,
        env=env,
        creationflags=flags,
    )
    elapsed_ms = (time.perf_counter() - started) * 1000.0
    return elapsed_ms, proc.returncode, proc.stdout, proc.stderr.decode("utf-8", errors="replace")


def drain_query_pages(
    session: ProtocolSession,
    cache_root: Path,
    base_query: dict[str, Any],
    max_pages: int = 200,
) -> tuple[float, list[dict[str, Any]], bool, int]:
    total_ms = 0.0
    total_bytes = 0
    items: list[dict[str, Any]] = []
    cursor: str | None = None
    truncated = False
    for page_idx in range(max_pages):
        query = dict(base_query)
        if cursor is not None:
            query["cursor"] = cursor
        ms, results, nbytes = session.call(
            {
                "kind": "project_index_query",
                "cacheRoot": str(cache_root),
                "query": query,
            }
        )
        total_ms += ms
        total_bytes += nbytes
        page = results[-1]["page"]
        items.extend(page.get("items", []))
        cursor = page.get("nextCursor")
        if not cursor:
            break
        if page_idx == max_pages - 1:
            truncated = True
    return total_ms, items, truncated, total_bytes


def drain_cold_query_pages(
    executable: Path,
    cache_root: Path,
    base_query: dict[str, Any],
    max_pages: int = 200,
) -> tuple[float, list[dict[str, Any]], bool, int]:
    """Drain all pages via cold single-shot `uasset protocol` processes (1 process per page)."""
    total_ms = 0.0
    total_bytes = 0
    items: list[dict[str, Any]] = []
    cursor: str | None = None
    truncated = False
    for page_idx in range(max_pages):
        query = dict(base_query)
        if cursor is not None:
            query["cursor"] = cursor
        ms, results, nbytes = run_cold_protocol(
            executable,
            {
                "kind": "project_index_query",
                "cacheRoot": str(cache_root),
                "query": query,
            },
        )
        total_ms += ms
        total_bytes += nbytes
        page = results[-1]["page"]
        items.extend(page.get("items", []))
        cursor = page.get("nextCursor")
        if not cursor:
            break
        if page_idx == max_pages - 1:
            truncated = True
    return total_ms, items, truncated, total_bytes


def pick_median_file(project_root: Path, rel_paths: list[str]) -> dict[str, Any] | None:
    existing: list[tuple[int, str]] = []
    for rel in rel_paths:
        full = project_root / rel
        if full.is_file():
            existing.append((full.stat().st_size, rel.replace("\\", "/")))
    if not existing:
        return None
    existing.sort(key=lambda pair: (pair[0], pair[1]))
    idx = min(len(existing) - 1, (len(existing) * 3) // 4)
    size_bytes, rel_path = existing[idx]
    return {"relative_path": rel_path, "size_bytes": size_bytes}


def build_sample_manifest(
    session: ProtocolSession,
    project_root: Path,
    cache_root: Path,
    project_id: str,
    generation: int,
) -> dict[str, Any]:
    class_probes: dict[str, tuple[str, list[str]]] = {
        "datatable": ("exact_classes", ["/Script/Engine.DataTable"]),
        "dataasset": ("class_name_suffixes", ["DataAsset"]),
        "blueprint": ("exact_classes", ["/Script/Engine.Blueprint"]),
        "widget_blueprint": ("exact_classes", ["/Script/UMGEditor.WidgetBlueprint"]),
        "level_sequence": ("exact_classes", ["/Script/LevelSequence.LevelSequence"]),
        "texture2d": ("exact_classes", ["/Script/Engine.Texture2D"]),
    }
    samples: dict[str, Any] = {}
    counts: dict[str, int] = {}

    for key, (query_kind, values) in class_probes.items():
        _, items, _, _ = drain_query_pages(
            session,
            cache_root,
            {
                "kind": query_kind,
                "projectId": project_id,
                "expectedGeneration": generation,
                "limit": 1024,
                "values": values,
            },
            max_pages=4,
        )
        rel_paths = [item["packagePath"] for item in items if "packagePath" in item]
        counts[key] = len(rel_paths)
        picked = pick_median_file(project_root, rel_paths)
        if picked is not None:
            samples[key] = picked

    _, map_items, _, _ = drain_query_pages(
        session,
        cache_root,
        {
            "kind": "maps",
            "projectId": project_id,
            "expectedGeneration": generation,
            "limit": 1024,
        },
        max_pages=4,
    )
    map_paths = [
        item["mapPath"] if "mapPath" in item else item["packagePath"]
        for item in map_items
        if "mapPath" in item or "packagePath" in item
    ]
    counts["map"] = len(map_paths)
    picked_map = pick_median_file(project_root, map_paths)
    if picked_map is not None:
        samples["map"] = picked_map

    dep_target = (
        samples.get("map")
        or samples.get("blueprint")
        or samples.get("widget_blueprint")
        or samples.get("datatable")
    )
    ref_target = samples.get("blueprint") or samples.get("datatable") or samples.get("texture2d")
    if dep_target is not None:
        _, dep_items, _, _ = drain_query_pages(
            session,
            cache_root,
            {
                "kind": "dependencies",
                "projectId": project_id,
                "expectedGeneration": generation,
                "limit": 64,
                "paths": [dep_target["relative_path"]],
                "transitive": False,
                "edges": {"hard": True},
            },
            max_pages=1,
        )
        for item in dep_items:
            for dep in item.get("dependencies", []):
                p = dep.get("packagePath")
                if p and p != dep_target["relative_path"] and (project_root / p).is_file():
                    ref_target = {
                        "relative_path": p.replace("\\", "/"),
                        "size_bytes": (project_root / p).stat().st_size,
                    }
                    break
            if ref_target and ref_target["relative_path"] != (samples.get("blueprint") or {}).get("relative_path"):
                break

    return {
        "schema_version": 2,
        "project_root": str(project_root.resolve()),
        "sampled_class_counts_capped": counts,
        "samples": samples,
        "dependency_target": dep_target,
        "referencer_target": ref_target,
        "name_probes": ["TextProperty", "StaticMesh", "__UE_SHED_ABSENT_NAME_PROBE__"],
        "scan_class_probe": "/Script/Engine.PlayerStart",
    }


def render_markdown(report: dict[str, Any], baseline: dict[str, Any] | None = None) -> str:
    lines: list[str] = []
    meta = report["meta"]
    lines.append("# UE Shed Phase 1 Benchmark Report")
    lines.append("")
    lines.append(f"- **Timestamp (UTC):** {meta['timestamp_utc']}")
    lines.append(f"- **Reader:** `{meta['reader']}`")
    lines.append(f"- **Project:** `{meta['project_root']}`")
    lines.append(f"- **Indexed packages:** {meta.get('indexed_packages', '?')} (diagnostics: {meta.get('index_failures', '?')})")
    lines.append(f"- **CPU / OS:** {meta['platform']} ({meta['cpu_count']} logical CPUs)")
    lines.append("")
    if baseline is None:
        lines.append("| Benchmark | Runs | p50 (ms) | Mean (ms) | Count | Output KiB | Detail |")
        lines.append("| --- | ---: | ---: | ---: | ---: | ---: | --- |")
    else:
        lines.append("| Benchmark | Base p50 (ms) | New p50 (ms) | Delta | Count (base->new) | Digest | Detail |")
        lines.append("| --- | ---: | ---: | ---: | ---: | --- | --- |")

    base_benches = baseline.get("benchmarks", {}) if baseline else {}
    for name, entry in report["benchmarks"].items():
        timing = entry.get("timing", {})
        detail = entry.get("detail", "")
        count = entry.get("count")
        out_bytes = entry.get("output_bytes")
        out_kib = round(out_bytes / 1024.0, 1) if isinstance(out_bytes, (int, float)) else "-"
        if baseline is None:
            lines.append(
                f"| `{name}` | {timing.get('runs', 0)} | {timing.get('p50_ms', 'n/a')} | "
                f"{timing.get('mean_ms', 'n/a')} | {count if count is not None else '-'} | "
                f"{out_kib} | {detail} |"
            )
        else:
            b_entry = base_benches.get(name)
            b_p50 = b_entry.get("timing", {}).get("p50_ms") if b_entry else None
            n_p50 = timing.get("p50_ms")
            if isinstance(b_p50, (int, float)) and isinstance(n_p50, (int, float)) and b_p50 > 0:
                pct = ((n_p50 - b_p50) / b_p50) * 100.0
                delta = f"{pct:+.1f}%"
            else:
                delta = "n/a"
            b_cnt = b_entry.get("count") if b_entry else None
            cnt_col = f"{b_cnt}->{count}" if b_cnt is not None or count is not None else "-"
            b_dig = b_entry.get("sha256") if b_entry else None
            n_dig = entry.get("sha256")
            dig_status = "MATCH" if (b_dig and n_dig and b_dig == n_dig) else ("DIFF" if (b_dig and n_dig) else "-")
            lines.append(
                f"| `{name}` | {b_p50 if b_p50 is not None else 'n/a'} | "
                f"{n_p50 if n_p50 is not None else 'n/a'} | {delta} | {cnt_col} | {dig_status} | {detail} |"
            )
    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project", type=Path, required=True, help="Unreal project root containing Content/")
    parser.add_argument("--reader", type=Path, required=True, help="Path to uasset executable")
    parser.add_argument("--output", type=Path, required=True, help="Output directory for report.json and report.md")
    parser.add_argument("--cache-root", type=Path, default=None, help="Disposable cache directory (defaults inside output)")
    parser.add_argument("--manifest", type=Path, default=None, help="Existing sample-manifest.json to pin exact assets")
    parser.add_argument("--compare", type=Path, default=None, help="Baseline report.json to diff timings and digests")
    parser.add_argument("--cli-help-cmd", type=str, default=None, help="Optional shell command to measure TS CLI --help startup")
    parser.add_argument("--runs", type=int, default=3, help="Timed runs per warm query/inspect benchmark (default 3)")
    parser.add_argument("--cold-runs", type=int, default=1, help="Cold index rebuild runs after warmup (default 1)")
    parser.add_argument("--skip-cold-index", action="store_true", help="Reuse existing cache instead of deleting & rebuilding")
    parser.add_argument("--skip-full-scan", action="store_true", help="Skip multi-package full scan benchmark")
    args = parser.parse_args()

    project_root = args.project.resolve()
    reader = args.reader.resolve()
    out_dir = args.output.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    cache_root = (args.cache_root or (out_dir / "cache")).resolve()

    if not (project_root / "Content").is_dir():
        print(f"error: {project_root} has no Content directory", file=sys.stderr)
        return 2
    if not reader.is_file():
        print(f"error: reader not found: {reader}", file=sys.stderr)
        return 2

    benchmarks: dict[str, Any] = {}

    # 0. Optional TS CLI startup overhead
    if args.cli_help_cmd:
        cli_args = shlex.split(args.cli_help_cmd, posix=False)
        env = dict(os.environ)
        env["UE_SHED_UASSET_EXECUTABLE"] = str(reader)
        env["UE_SHED_UASSET_AUTO_BUILD"] = "0"
        cli_samples: list[float] = []
        cli_bytes = 0
        for _ in range(max(1, min(args.runs, 2))):
            ms, rc, stdout, stderr = run_cold_command(cli_args, timeout_s=120.0, env=env)
            if rc != 0:
                raise RuntimeError(f"CLI help failed (rc={rc}): {stderr}")
            cli_samples.append(ms)
            cli_bytes = len(stdout)
        benchmarks["cli.startup_help"] = {
            "timing": summarize_samples(cli_samples),
            "output_bytes": cli_bytes,
            "detail": args.cli_help_cmd,
        }

    session = ProtocolSession(reader)

    try:
        # 1. Cold Project Index rebuild (warm-OS fair rebuild: optional uncached prime, then timed rebuild)
        project_id = ""
        generation = 0
        indexed_packages = 0
        index_failures = 0

        if not args.skip_cold_index:
            cold_samples: list[float] = []
            for _ in range(max(1, args.cold_runs)):
                if cache_root.exists():
                    shutil.rmtree(cache_root)
                cache_root.mkdir(parents=True, exist_ok=True)
                ms, results, _ = session.call(
                    {
                        "kind": "project_index_rebuild",
                        "cacheRoot": str(cache_root),
                        "projectRoot": str(project_root),
                    }
                )
                cold_samples.append(ms)
                summary = results[-1]["summary"]
                project_id = summary["projectId"]
                generation = summary["generation"]
                indexed_packages = summary.get("packageCount", 0)
                index_failures = len(summary.get("diagnostics", [])) + summary.get("omittedDiagnostics", 0)
            benchmarks["index.cold_rebuild"] = {
                "timing": summarize_samples(cold_samples),
                "count": indexed_packages,
                "detail": f"{indexed_packages} packages, {index_failures} diagnostics",
            }
        else:
            cache_root.mkdir(parents=True, exist_ok=True)
            ms, results, _ = session.call(
                {
                    "kind": "project_index_refresh",
                    "cacheRoot": str(cache_root),
                    "projectRoot": str(project_root),
                }
            )
            summary = results[-1]["summary"]
            project_id = summary["projectId"]
            generation = summary["generation"]
            indexed_packages = summary.get("packageCount", 0)
            index_failures = len(summary.get("diagnostics", [])) + summary.get("omittedDiagnostics", 0)

        # 2. Warm unchanged refresh + status
        warm_samples: list[float] = []
        for _ in range(args.runs):
            ms, results, _ = session.call(
                {
                    "kind": "project_index_refresh",
                    "cacheRoot": str(cache_root),
                    "projectRoot": str(project_root),
                }
            )
            warm_samples.append(ms)
            generation = results[-1]["summary"]["generation"]
        benchmarks["index.warm_refresh"] = {
            "timing": summarize_samples(warm_samples),
            "count": indexed_packages,
            "detail": f"gen={generation}",
        }

        status_samples: list[float] = []
        for _ in range(args.runs):
            ms, _, _ = session.call(
                {
                    "kind": "project_index_status",
                    "cacheRoot": str(cache_root),
                    "projectRoot": str(project_root),
                }
            )
            status_samples.append(ms)
        benchmarks["index.status"] = {
            "timing": summarize_samples(status_samples),
            "detail": f"gen={generation}",
        }

        # 3. Load or build deterministic sample manifest
        manifest_path = out_dir / "sample-manifest.json"
        if args.manifest is not None:
            manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
        else:
            manifest = build_sample_manifest(session, project_root, cache_root, project_id, generation)
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

        # 4. Project Index queries: warm session AND cold single-shot protocol
        def count_query_results(query: dict[str, Any], items: list[dict[str, Any]]) -> int:
            if query.get("kind") == "dependencies" and not query.get("transitive"):
                return sum(len(item.get("dependencies", [])) for item in items)
            return len(items)

        def bench_query(name: str, query: dict[str, Any], max_pages: int = 80, also_cold: bool = False) -> None:
            samples: list[float] = []
            last_items: list[dict[str, Any]] = []
            truncated = False
            last_bytes = 0
            for _ in range(args.runs):
                ms, items, trunc, nbytes = drain_query_pages(session, cache_root, query, max_pages=max_pages)
                samples.append(ms)
                last_items = items
                truncated = trunc
                last_bytes = nbytes
            digest = sha256_json([item.get("packagePath") or item.get("mapPath") for item in last_items])
            n_count = count_query_results(query, last_items)
            benchmarks[name] = {
                "timing": summarize_samples(samples),
                "count": n_count,
                "output_bytes": last_bytes,
                "truncated": truncated,
                "sha256": digest,
                "detail": f"{n_count} items" + (" (capped)" if truncated else ""),
            }
            if also_cold:
                cold_s: list[float] = []
                cold_items: list[dict[str, Any]] = []
                cold_bytes = 0
                cold_trunc = False
                for _ in range(args.runs):
                    ms, items, trunc, nbytes = drain_cold_query_pages(reader, cache_root, query, max_pages=max_pages)
                    cold_s.append(ms)
                    cold_items = items
                    cold_bytes = nbytes
                    cold_trunc = trunc
                cold_count = count_query_results(query, cold_items)
                benchmarks[name.replace("index.", "index.cold_", 1)] = {
                    "timing": summarize_samples(cold_s),
                    "count": cold_count,
                    "output_bytes": cold_bytes,
                    "truncated": cold_trunc,
                    "sha256": sha256_json([item.get("packagePath") or item.get("mapPath") for item in cold_items]),
                    "detail": f"{cold_count} items (cold proc/page)" + (" (capped)" if cold_trunc else ""),
                }

        bench_query(
            "index.query.maps",
            {"kind": "maps", "projectId": project_id, "expectedGeneration": generation, "limit": 1024},
        )
        bench_query(
            "index.query.class_datatables",
            {
                "kind": "exact_classes",
                "projectId": project_id,
                "expectedGeneration": generation,
                "limit": 1024,
                "values": ["/Script/Engine.DataTable"],
            },
        )
        bench_query(
            "index.query.class_blueprints",
            {
                "kind": "exact_classes",
                "projectId": project_id,
                "expectedGeneration": generation,
                "limit": 1024,
                "values": ["/Script/Engine.Blueprint"],
            },
        )
        for probe in manifest["name_probes"]:
            safe = probe.lower().replace("_", "").replace("-", "")[:24]
            bench_query(
                f"index.query.name.{safe}",
                {
                    "kind": "serialized_names",
                    "projectId": project_id,
                    "expectedGeneration": generation,
                    "limit": 1024,
                    "values": [probe],
                },
                also_cold=(probe == "StaticMesh"),
            )

        # 5. Dependency graph queries (direct & transitive, warm session + cold single-shot)
        dep_target = manifest.get("dependency_target")
        if dep_target is not None:
            rel = dep_target["relative_path"]
            bench_query(
                "index.deps.direct",
                {
                    "kind": "dependencies",
                    "projectId": project_id,
                    "expectedGeneration": generation,
                    "limit": 1024,
                    "paths": [rel],
                    "transitive": False,
                    "edges": {},
                },
                also_cold=True,
            )
            bench_query(
                "index.deps.closure_hard",
                {
                    "kind": "dependencies",
                    "projectId": project_id,
                    "expectedGeneration": generation,
                    "limit": 1024,
                    "paths": [rel],
                    "transitive": True,
                    "edges": {"hard": True},
                },
                also_cold=True,
            )
            bench_query(
                "index.deps.closure_all",
                {
                    "kind": "dependencies",
                    "projectId": project_id,
                    "expectedGeneration": generation,
                    "limit": 1024,
                    "paths": [rel],
                    "transitive": True,
                    "edges": {},
                },
            )

        ref_target = manifest.get("referencer_target")
        if ref_target is not None:
            rel = ref_target["relative_path"]
            bench_query(
                "index.refs.direct",
                {
                    "kind": "dependents",
                    "projectId": project_id,
                    "expectedGeneration": generation,
                    "limit": 1024,
                    "paths": [rel],
                    "transitive": False,
                    "edges": {},
                    "classes": [],
                },
                also_cold=True,
            )
            bench_query(
                "index.refs.transitive",
                {
                    "kind": "dependents",
                    "projectId": project_id,
                    "expectedGeneration": generation,
                    "limit": 1024,
                    "paths": [rel],
                    "transitive": True,
                    "edges": {"hard": True},
                    "classes": [],
                },
            )

        # 5b. Native `uasset index` single-shot cached diagnostics (`namegrep`, `refs`, `closure`)
        for probe in manifest.get("name_probes", []):
            safe = probe.lower().replace("_", "").replace("-", "")[:24]
            if probe == "StaticMesh":
                ng_samples: list[float] = []
                ng_count = 0
                ng_bytes = 0
                for _ in range(args.runs):
                    ms, rc, stdout, stderr = run_cold_command(
                        [str(reader), "index", "namegrep", str(project_root), f"^{probe}$", "--cached", "--cache", str(cache_root)],
                        timeout_s=120.0,
                    )
                    if rc != 0:
                        raise RuntimeError(f"uasset index namegrep failed (rc={rc}): {stderr[:300]}")
                    ng_samples.append(ms)
                    ng_bytes = len(stdout)
                    ng_count = sum(1 for ln in stdout.splitlines() if ln.strip())
                benchmarks[f"index.cli_namegrep.{safe}"] = {
                    "timing": summarize_samples(ng_samples),
                    "count": ng_count,
                    "output_bytes": ng_bytes,
                    "detail": f"uasset index namegrep ^{probe}$ --cached ({ng_count} pkgs)",
                }

        # 0b. Native `uasset --help` startup latency
        native_help_samples: list[float] = []
        run_cold_command([str(reader), "--help"])  # warmup
        for _ in range(args.runs):
            ms, rc, stdout, stderr = run_cold_command([str(reader), "--help"])
            if rc != 0:
                raise RuntimeError(f"uasset --help failed (rc={rc}): {stderr[:300]}")
            native_help_samples.append(ms)
        benchmarks["cli.native_help"] = {
            "timing": summarize_samples(native_help_samples),
            "detail": "uasset --help",
        }

        # 6. Multi-package filtered query (new header-first parallel `uasset query`)
        scan_cls = manifest.get("scan_class_probe", "/Script/Engine.PlayerStart")
        short_cls = scan_cls.rsplit(".", 1)[-1]
        content_dir = project_root / "Content"
        query_target = str(content_dir if content_dir.is_dir() else project_root)
        query_samples: list[float] = []
        query_bytes = 0
        query_hits = 0
        run_cold_command(
            [str(reader), "query", query_target, "--ext", ".umap", "--class", f"^{short_cls}$", "--quiet"]
        )
        for _ in range(args.runs):
            ms, rc, stdout, stderr = run_cold_command(
                [str(reader), "query", query_target, "--ext", ".umap", "--class", f"^{short_cls}$", "--quiet"],
                timeout_s=120.0,
            )
            if rc != 0:
                raise RuntimeError(f"uasset query failed (rc={rc}): {stderr[:300]}")
            query_samples.append(ms)
            query_bytes = len(stdout)
            query_hits = sum(1 for ln in stdout.splitlines() if ln.strip())
        benchmarks["query.maps.class_filter"] = {
            "timing": summarize_samples(query_samples),
            "count": query_hits,
            "output_bytes": query_bytes,
            "detail": f"uasset query --ext .umap --class ^{short_cls}$ ({query_hits} hits, {round(query_bytes / 1024, 1)} KiB)",
        }

        query_fields_samples: list[float] = []
        query_fields_bytes = 0
        query_fields_hits = 0
        run_cold_command(
            [
                str(reader),
                "query",
                query_target,
                "--ext",
                ".umap",
                "--class",
                f"^{short_cls}$",
                "--fields",
                "PlayerStartTag",
                "--child-fields",
                "RelativeLocation",
                "--quiet",
            ]
        )
        for _ in range(args.runs):
            ms, rc, stdout, stderr = run_cold_command(
                [
                    str(reader),
                    "query",
                    query_target,
                    "--ext",
                    ".umap",
                    "--class",
                    f"^{short_cls}$",
                    "--fields",
                    "PlayerStartTag",
                    "--child-fields",
                    "RelativeLocation",
                    "--quiet",
                ],
                timeout_s=120.0,
            )
            if rc != 0:
                raise RuntimeError(f"uasset query+fields failed (rc={rc}): {stderr[:300]}")
            query_fields_samples.append(ms)
            query_fields_bytes = len(stdout)
            query_fields_hits = sum(1 for ln in stdout.splitlines() if ln.strip())
        benchmarks["query.maps.class_filter_fields"] = {
            "timing": summarize_samples(query_fields_samples),
            "count": query_fields_hits,
            "output_bytes": query_fields_bytes,
            "detail": f"uasset query --ext .umap --class ^{short_cls}$ --fields/--child-fields ({query_fields_hits} hits)",
        }

        # 6b. Multi-package filtered full scan (legacy unfiltered full scan comparison)
        if not args.skip_full_scan:
            scan_samples: list[float] = []
            scan_bytes = 0
            scan_count = 0
            for _ in range(max(1, min(args.runs, 2))):
                ms, rc, stdout, stderr = run_cold_command(
                    [str(reader), "scan", str(project_root), "--depth", "full", "--class", scan_cls, "--format", "json"],
                    timeout_s=300.0,
                )
                if rc not in (0, 6):
                    raise RuntimeError(f"uasset scan failed (rc={rc}): {stderr[:300]}")
                scan_samples.append(ms)
                scan_bytes = len(stdout)
                scan_count = stdout.count(b'"event":"asset"')
            benchmarks["scan.full.class_filter"] = {
                "timing": summarize_samples(scan_samples),
                "count": scan_count,
                "output_bytes": scan_bytes,
                "detail": f"{scan_cls} ({scan_count} pkgs, {round(scan_bytes / (1024 * 1024), 2)} MiB JSON)",
            }

        # 6c. Fast single-package query primitives (`info`, `names`, `dt`)
        if "map" in manifest.get("samples", {}):
            map_path = str((project_root / manifest["samples"]["map"]["relative_path"]).resolve())
            info_samples: list[float] = []
            names_samples: list[float] = []
            for _ in range(args.runs):
                ms, rc, _, _ = run_cold_command([str(reader), "info", map_path])
                if rc == 0:
                    info_samples.append(ms)
                ms, rc, _, _ = run_cold_command([str(reader), "names", map_path])
                if rc == 0:
                    names_samples.append(ms)
            if info_samples:
                benchmarks["info.cold.map"] = {
                    "timing": summarize_samples(info_samples),
                    "detail": f"uasset info ({manifest['samples']['map']['relative_path']})",
                }
            if names_samples:
                benchmarks["names.cold.map"] = {
                    "timing": summarize_samples(names_samples),
                    "detail": f"uasset names ({manifest['samples']['map']['relative_path']})",
                }
        if "datatable" in manifest.get("samples", {}):
            dt_path = str((project_root / manifest["samples"]["datatable"]["relative_path"]).resolve())
            dt_samples: list[float] = []
            for _ in range(args.runs):
                ms, rc, _, _ = run_cold_command([str(reader), "dt", dt_path, "--format", "table"])
                if rc == 0:
                    dt_samples.append(ms)
            if dt_samples:
                benchmarks["dt.cold.datatable"] = {
                    "timing": summarize_samples(dt_samples),
                    "detail": f"uasset dt --format table ({manifest['samples']['datatable']['relative_path']})",
                }
        if "map" in manifest.get("samples", {}):
            map_path = str((project_root / manifest["samples"]["map"]["relative_path"]).resolve())
            diff_same_samples: list[float] = []
            for _ in range(args.runs):
                ms, rc, _, _ = run_cold_command([str(reader), "diff", map_path, map_path])
                if rc == 0:
                    diff_same_samples.append(ms)
            if diff_same_samples:
                benchmarks["diff.cold.identical_map"] = {
                    "timing": summarize_samples(diff_same_samples),
                    "detail": f"uasset diff identical ({manifest['samples']['map']['relative_path']})",
                }
        if "datatable" in manifest.get("samples", {}) and "dataasset" in manifest.get("samples", {}):
            dt_path = str((project_root / manifest["samples"]["datatable"]["relative_path"]).resolve())
            da_path = str((project_root / manifest["samples"]["dataasset"]["relative_path"]).resolve())
            diff_distinct_samples: list[float] = []
            diff_bytes = 0
            for _ in range(args.runs):
                ms, rc, stdout, _ = run_cold_command([str(reader), "diff", dt_path, da_path])
                if rc in (0, 1):
                    diff_distinct_samples.append(ms)
                    diff_bytes = len(stdout)
            if diff_distinct_samples:
                benchmarks["diff.cold.distinct"] = {
                    "timing": summarize_samples(diff_distinct_samples),
                    "output_bytes": diff_bytes,
                    "detail": "uasset diff (datatable vs dataasset)",
                }

        # 7. Single-package inspection (warm protocol-session + cold process)
        for sample_kind, info in manifest.get("samples", {}).items():
            asset_path = str((project_root / info["relative_path"]).resolve())
            size_kb = round(info["size_bytes"] / 1024.0, 1)

            sess_samples: list[float] = []
            last_res: dict[str, Any] | None = None
            sess_bytes = 0
            for _ in range(args.runs):
                ms, results, nbytes = session.call({"kind": "inspect", "assetPath": asset_path})
                sess_samples.append(ms)
                last_res = results[-1]
                sess_bytes = nbytes
            digest = sha256_json(last_res) if last_res is not None else None
            benchmarks[f"inspect.session.{sample_kind}"] = {
                "timing": summarize_samples(sess_samples),
                "output_bytes": sess_bytes,
                "sha256": digest,
                "asset": info["relative_path"],
                "detail": f"{info['relative_path']} ({size_kb} KiB)",
            }

            cold_samples = []
            cold_bytes = 0
            for _ in range(args.runs):
                ms, rc, stdout, stderr = run_cold_command([str(reader), "inspect", asset_path, "--format", "json"])
                if rc not in (0, 6):
                    raise RuntimeError(f"uasset inspect failed (rc={rc}) on {asset_path}: {stderr}")
                cold_samples.append(ms)
                cold_bytes = len(stdout)
            benchmarks[f"inspect.cold.{sample_kind}"] = {
                "timing": summarize_samples(cold_samples),
                "output_bytes": cold_bytes,
                "asset": info["relative_path"],
                "detail": f"{size_kb} KiB -> {round(cold_bytes / 1024.0, 1)} KiB JSON",
            }

        # Specialized projections
        specialized = [
            ("authoring.session.datatable", "datatable", "authoring"),
            ("blueprint.session.blueprint", "blueprint", "blueprint"),
            ("sequence.session.level_sequence", "level_sequence", "level_sequence"),
        ]
        for bench_name, sample_kind, op_kind in specialized:
            info = manifest.get("samples", {}).get(sample_kind)
            if info is None:
                continue
            asset_path = str((project_root / info["relative_path"]).resolve())
            samples_ms: list[float] = []
            last_res = None
            last_bytes = 0
            for _ in range(args.runs):
                ms, results, nbytes = session.call({"kind": op_kind, "assetPath": asset_path})
                samples_ms.append(ms)
                last_res = results[-1]
                last_bytes = nbytes
            benchmarks[bench_name] = {
                "timing": summarize_samples(samples_ms),
                "output_bytes": last_bytes,
                "sha256": sha256_json(last_res) if last_res is not None else None,
                "asset": info["relative_path"],
                "detail": info["relative_path"],
            }
    finally:
        session.close()

    report = {
        "schema_version": 2,
        "meta": {
            "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "reader": str(reader),
            "project_root": str(project_root),
            "indexed_packages": indexed_packages,
            "index_failures": index_failures,
            "platform": f"{platform.system()} {platform.release()} ({platform.machine()})",
            "cpu_count": os.cpu_count(),
        },
        "manifest": manifest,
        "benchmarks": benchmarks,
    }

    baseline = json.loads(args.compare.read_text(encoding="utf-8")) if args.compare else None
    (out_dir / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    md = render_markdown(report, baseline=baseline)
    (out_dir / "report.md").write_text(md, encoding="utf-8")
    print(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
