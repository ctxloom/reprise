#!/usr/bin/env python3
"""S0.1 Python oracle: resolve every intra-repo import to a file, independently
of reprise's resolver, using the standard library's own machinery.

Two properties the plan (SIMILARITY-IR / §8.5) requires:
  - It NEVER imports corpus code. Importing flask's package __init__ would run
    it and demand its third-party deps; it is also a correctness hazard. We only
    ever call `importlib.util.spec_from_file_location`-free path arithmetic and
    read the filesystem. Resolution is component-by-component against discovered
    roots, exactly mirroring how CPython would find the module.
  - Edges are (importing_file, resolved_file), both repo-root-relative, matching
    the granularity reprise's Python resolver emits (node = file, §4.2).

Output: TSV `from<TAB>to` per intra-repo edge, one per line, to stdout. Imports
that resolve outside the repo (stdlib / site-packages) are dropped — the metric
is intra-repo. Usage: py_import_oracle.py <repo-root>
"""

import ast
import os
import sys


def py_files(root):
    for dirpath, dirnames, filenames in os.walk(root):
        # Match reprise's own exclusion: never descend vendored/test-fixture or
        # VCS dirs (redis keeps third-party sources under deps/).
        dirnames[:] = [d for d in dirnames if d not in (".git", "deps")]
        for f in filenames:
            if f.endswith(".py"):
                yield os.path.join(dirpath, f)


def discover_roots(root, files):
    """Search roots = the repo root, `src/` if present, and any directory that
    is the top of an __init__.py package chain. Mirrors the resolver's rule so
    the two agree on scope rather than on luck."""
    roots = {root}
    src = os.path.join(root, "src")
    if os.path.isdir(src):
        roots.add(src)

    def is_pkg(d):
        return os.path.isfile(os.path.join(d, "__init__.py"))

    for f in files:
        d = os.path.dirname(f)
        if not is_pkg(d):
            continue
        cur = d
        parent = os.path.dirname(cur)
        while parent != cur and is_pkg(parent):
            cur, parent = parent, os.path.dirname(parent)
        roots.add(os.path.dirname(cur))  # the dir CONTAINING the top package
    return roots


def resolve_module(parts, roots):
    """Component-by-component: walk `parts` under each root, most-specific root
    first, landing on `<path>.py`, `<path>/__init__.py`, or a namespace dir.
    Returns an absolute file path or None. Never imports anything."""
    for base in sorted(roots, key=len, reverse=True):
        cur = base
        ok = True
        for i, p in enumerate(parts):
            nxt = os.path.join(cur, p)
            last = i == len(parts) - 1
            if last:
                mod = nxt + ".py"
                if os.path.isfile(mod):
                    return mod
                init = os.path.join(nxt, "__init__.py")
                if os.path.isfile(init):
                    return init
                if os.path.isdir(nxt):  # namespace package
                    return nxt
                ok = False
            else:
                if not os.path.isdir(nxt):
                    ok = False
                    break
                cur = nxt
        if ok and not parts:
            return None
    return None


def package_parts(path, root, roots):
    """The dotted package of the file at `path` — its directory relative to the
    most-specific containing root, as path components."""
    d = os.path.dirname(path)
    best = max((r for r in roots if d == r or d.startswith(r + os.sep)),
               key=len, default=root)
    rel = os.path.relpath(d, best)
    return [] if rel == "." else rel.split(os.sep)


def main():
    root = os.path.realpath(sys.argv[1])
    files = list(py_files(root))
    roots = discover_roots(root, files)
    edges = set()
    for path in files:
        try:
            tree = ast.parse(open(path, encoding="utf-8", errors="replace").read())
        except SyntaxError:
            continue
        pkg = package_parts(path, root, roots)
        for node in ast.walk(tree):
            targets = []
            if isinstance(node, ast.Import):
                targets = [n.name.split(".") for n in node.names]
            elif isinstance(node, ast.ImportFrom):
                if node.level:  # relative: climb `level-1` from this package
                    base = pkg[: len(pkg) - (node.level - 1)] if node.level - 1 else pkg[:]
                    mod = node.module.split(".") if node.module else []
                    targets = [base + mod]
                elif node.module:
                    targets = [node.module.split(".")]
            for parts in targets:
                resolved = resolve_module(parts, roots)
                if resolved is None:
                    continue
                to = os.path.relpath(resolved, root)
                frm = os.path.relpath(path, root)
                if to != frm:
                    edges.add((frm, to))
    for frm, to in sorted(edges):
        print(f"{frm}\t{to}")


if __name__ == "__main__":
    main()
