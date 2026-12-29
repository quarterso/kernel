#!/usr/bin/env python3
"""Turns what `tee` caught of a clangd session into clangd.jsonl. Usage: record.py BASE > clangd.jsonl"""
import json
import sys


def messages(path):
    data = open(path, "rb").read()
    while data:
        head, _, data = data.partition(b"\r\n\r\n")
        length = next(int(h.split(b":")[1]) for h in head.split(b"\r\n") if h.lower().startswith(b"content-length"))
        yield json.loads(data[:length])
        data = data[length:]


asked = {m["id"]: m for m in messages(sys.argv[1] + ".in") if "method" in m and "id" in m}
root = next(m for m in asked.values() if m["method"] == "initialize")["params"]["rootUri"]
applied = []
lines = []
for m in messages(sys.argv[1] + ".out"):
    if m.get("method") == "workspace/applyEdit":
        applied.append(m["params"])
    elif m.get("method") == "textDocument/publishDiagnostics":
        lines.append({"diagnostics": m["params"]})
    elif "method" not in m and m["id"] in asked:
        question = asked[m["id"]]
        line = {"method": question["method"], "answer": {k: m[k] for k in ("result", "error") if k in m}}
        if question["method"] != "initialize":
            line["params"] = question.get("params")
        if question["method"] == "workspace/executeCommand":
            line["applied"], applied = applied, []
        if line not in lines:
            lines.append(line)
for line in lines:
    print(json.dumps(line, ensure_ascii=False, separators=(",", ":")).replace(root, "file://ROOT"))
