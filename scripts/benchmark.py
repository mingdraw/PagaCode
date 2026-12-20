"""Measure local PagaCode JSONL calls against a disposable, generated Java project."""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager


class Client:
    def __init__(self, process):
        self.proc, self.seq = process, 0

    def call(self, op, **args):
        self.seq += 1
        request = json.dumps(dict(op=op, args=args, id=self.seq)).encode() + b"\n"
        started = time.perf_counter()
        self.proc.stdin.write(request)
        self.proc.stdin.flush()
        raw = self.proc.stdout.readline()
        elapsed = 1000 * (time.perf_counter() - started)
        frame = json.loads(raw)
        if "error" in frame or frame["id"] != self.seq:
            raise RuntimeError(frame)
        return frame["result"], elapsed, len(raw)


@contextmanager
def connect(binary, env, project):
    with subprocess.Popen([binary, "serve"], env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as proc:
        try:
            c = Client(proc)
            c.call("hello", protocol=1, project=project, access="code")
            yield c
        finally:
            proc.stdin.close()
            proc.wait(timeout=5)


def sample(count):
    for i in range(count):
        name = f"Ledger{i:05d}"
        yield name, (
            f"package example;\npublic class {name} {{\n"
            + "".join(f"    int compute{j:03d}(int value) {{ return value + {j}; }}\n"
                      for j in range(160))
            + f"    int lookup{name}(int key) {{ return {name}.helper{name}(key) + {i}; }}\n"
            + f"    static int helper{name}(int key) {{ return key; }}\n}}\n"
        )


def measure_tokens(results):
    """Count compact result JSON as returned in project MCP tool text."""
    # Run only after timing. The optional tokenizer uses bundled local data.
    payloads = {
        label: json.dumps(result, ensure_ascii=False, separators=(",", ":"))
        for label, result in results.items()
    }
    script = """
const {getEncoding} = require('js-tiktoken');
const enc = getEncoding('o200k_base');
const results = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
const counts = Object.fromEntries(Object.entries(results).map(
  ([label, value]) => [label, enc.encode(value).length]));
process.stdout.write(JSON.stringify(counts));
"""
    raw = subprocess.check_output(
        ["node", "-e", script], input=json.dumps(payloads).encode())
    return json.loads(raw)


def measure(binary, count, rounds, tmp, tokens=False):
    root = tmp / "src"
    root.mkdir()
    size = 0
    for name, text in sample(count):
        file = root / (name + ".java")
        file.write_bytes(text.encode())
        size += file.stat().st_size
    env = dict(os.environ, PAGACODE_CONFIG=str(tmp / "state" / "projects.json"))
    out = dict(files=count, source_bytes=size, rounds=rounds)
    needle = "lookup" + name
    # A fresh, separate registration prevents this scan-only query from
    # warming the index being measured in the next pair of tests.
    subprocess.run([binary, "register", "regex", root, "--code", "--fts"],
                   env=env, stdout=subprocess.DEVNULL, check=True)
    with connect(binary, env, "regex") as c:
        page, elapsed, _ = c.call("search", query=needle + r"\(", regex=True)
        assert len(page["rows"]) == 1 and not page["incomplete"], page
        out["fts_first_regex_ms"] = elapsed
        assert not c.call("status")[0]["cache"]["indexed"]
    for mode in ("memory", "fts"):
        started = time.perf_counter()
        subprocess.run([binary, "register", mode, root, "--code", "--" + mode],
                       env=env, stdout=subprocess.DEVNULL, check=True)
        out[mode + "_registration_ms"] = (time.perf_counter() - started) * 1000
        with connect(binary, env, mode) as c:
            page, elapsed, _ = c.call("search", query=needle)
            assert len(page["rows"]) == 1 and not page["incomplete"], page
            out[mode + "_cold_ms"] = elapsed
            times = []
            for _ in range(rounds):
                page, elapsed, _ = c.call("search", query=needle)
                assert len(page["rows"]) == 1
                times.append(elapsed)
            out[mode + "_warm_p50_ms"] = statistics.median(times)
            out[mode + "_warm_max_ms"] = max(times)
    with connect(binary, env, "fts") as c:
        page, elapsed, _ = c.call("search", query=needle)
        assert len(page["rows"]) == 1
        out["fts_first_after_reconnect_ms"] = elapsed
        out["watching"] = c.call("status")[0]["cache"]["watching"]
        for label, word, expected in [("hit", needle, 1), ("miss", "absentSymbol", 0)]:
            times = []
            for _ in range(rounds):
                page, elapsed, _ = c.call("search", kind="symbol", query=word)
                assert len(page["rows"]) == expected and not page["incomplete"], page
                times.append(elapsed)
            out["fts_symbol_" + label + "_p50_ms"] = statistics.median(times)
        query = dict(query="compute100", limit=30)
        page, _, out["search_bytes"] = c.call("search", **query)
        same, _, out["same_search_bytes"] = c.call(
            "search", **query, if_result_sha256=page["result_sha256"])
        assert same["unchanged"]
        results = {"search": page, "same_search": same}
        graph_query = dict(symbol=needle, relation="calls", direction="out")
        times = []
        for _ in range(rounds):
            graph, elapsed, out["graph_bytes"] = c.call("graph", **graph_query)
            assert len(graph["edges"]) == 1 and graph["nodes"][1]["name"] == "helper" + name, graph
            times.append(elapsed)
        out["graph_p50_ms"] = statistics.median(times)
        repeat, _, out["same_graph_bytes"] = c.call(
            "graph", **graph_query, if_result_sha256=graph["result_sha256"])
        assert repeat["unchanged"]
        results.update(graph=graph, same_graph=repeat)
        match, _, out["symbol_search_bytes"] = c.call(
            "search", kind="symbol", query=needle)
        assert len(match["rows"]) == 1 and match["rows"][0]["path"] == file.name
        results["symbol_search"] = match
        doc, _, out["full_file_bytes"] = c.call(
            "read", files=[dict(path=file.name, max_lines=500)])
        assert doc["files"][0]["content"] == text
        which = dict(path=file.name, symbol=needle)
        small, _, out["symbol_bytes"] = c.call("read", files=[which])
        assert needle in small["files"][0]["content"]
        same, _, out["unchanged_bytes"] = c.call(
            "read", files=[dict(**which, if_sha256=small["files"][0]["sha256"])])
        assert same["files"][0]["unchanged"]
        results.update(full_file=doc, symbol=small, unchanged=same)
        new = "edited" + name
        started = time.perf_counter()
        file.write_bytes(text.replace(needle, new).encode())
        while True:
            hit, elapsed, _ = c.call("search", query=new)
            if hit["rows"] and not hit["incomplete"]:
                break
            if time.perf_counter() - started > 22:
                raise RuntimeError("change not observed")
            time.sleep(.025)
        out["updated_search_ms"] = elapsed
        out["change_visible_ms"] = (time.perf_counter() - started) * 1000
        assert not c.call("search", query=needle)[0]["rows"]
    out["index_bytes"] = sum(p.stat().st_size for p in (tmp / "state").glob("state-fts-*/*.sqlite*"))
    if tokens:
        out["result_tokens_o200k_base"] = measure_tokens(results)
    return {k: round(v, 3) if isinstance(v, float) else v for k, v in out.items()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=Path("target/release/pagacode"
                                                        + (".exe" if os.name == "nt" else "")))
    parser.add_argument("--files", type=int, default=1000)
    parser.add_argument("--rounds", type=int, default=15)
    parser.add_argument("--tokens", action="store_true",
                        help="also measure result tokens with local Node.js and js-tiktoken")
    args = parser.parse_args()
    if not 1 <= args.files <= 10000 or not 1 <= args.rounds <= 100:
        parser.error("expected 1–10000 files and 1–100 rounds")
    with tempfile.TemporaryDirectory(prefix="pagacode-bench-") as path:
        report = measure(args.bin.resolve(), args.files, args.rounds, Path(path).resolve(),
                         tokens=args.tokens)
        print(json.dumps(report, indent=2))
