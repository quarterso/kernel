"""Runs pytest, and tells Kernel of each test in a line of its own. What the project sets for pytest's own output,
such as "-q" or "log_cli", changes nothing here. The first argument is a file with the tests that are asked for."""
import json
import os
import sys

MARK = "\x1equarter "


def cut(text):
    lines = text.strip("\n").split("\n")
    if len(lines) > 400:
        lines = lines[:100] + ["[%d lines are left out here]" % (len(lines) - 400)] + lines[-300:]
    return "\n".join(lines)


class Teller:
    def __init__(self, only):
        self.only = only
        self.out = os.dup(1)
        self.root = os.getcwd()

    def tell(self, **what):
        what["said"] = cut(what.get("said") or "")
        while True:
            data = ("\n" + MARK + json.dumps(what, ensure_ascii=False) + "\n").encode("utf-8", "replace")
            if len(data) < 60000:
                break
            what["said"] = "[the beginning is left out here]\n" + what["said"][len(what["said"]) // 2:]
        while data:
            data = data[os.write(self.out, data):]

    def name(self, node):
        """Names begin at the folder of pytest's settings. Here they begin at the one that we are in."""
        path, sep, rest = node.partition("::")
        path = os.path.relpath(os.path.join(self.root, path), os.getcwd()).replace(os.sep, "/") if path else path
        return path + sep + rest

    def pytest_configure(self, config):
        self.root = str(getattr(config, "rootpath", None) or config.rootdir)

    def pytest_collection_modifyitems(self, config, items):
        if not self.only:
            return
        keep, drop = [], []
        for i in items:
            n = self.name(i.nodeid)
            (keep if any(n == o or n.startswith(o + "::") for o in self.only) else drop).append(i)
        if drop:
            config.hook.pytest_deselected(items=drop)
            items[:] = keep

    def what(self, report):
        said, place = "", None
        if report.failed:
            said = getattr(report, "longreprtext", None) or str(report.longrepr)
            for title, text in getattr(report, "sections", []):
                if text.strip():
                    said += "\n\n" + title + "\n" + text
            spots = []
            try:
                for e in report.longrepr.reprtraceback.reprentries:
                    at = getattr(e, "reprfileloc", None)
                    if at:
                        spots.append([at.path.replace(os.sep, "/"), at.lineno])
            except AttributeError:
                pass
            # The last one in the file of the test: those after it are inside of what it called.
            own = [s for s in spots if os.path.abspath(s[0]) == os.path.abspath(self.name(report.nodeid).partition("::")[0])]
            place = (own or spots or [None])[-1]
        elif report.skipped:
            why = getattr(report, "wasxfail", None)
            if why is None:
                why = report.longrepr[2] if isinstance(report.longrepr, tuple) else str(report.longrepr or "")
            said = why[9:] if why.startswith("Skipped: ") else why
        return {"said": said, "place": place}

    def pytest_runtest_logstart(self, nodeid, location):
        self.tell(at="begins", id=self.name(nodeid))

    def pytest_runtest_logreport(self, report):
        if report.outcome not in ("passed", "failed", "skipped"):
            # Another try of the same test comes.
            return
        state = report.outcome
        if state == "skipped" and hasattr(report, "wasxfail"):
            state = "passed"
        self.tell(at=report.when or "", id=self.name(report.nodeid), state=state, seconds=getattr(report, "duration", 0), **self.what(report))

    def pytest_collectreport(self, report):
        if report.failed or report.skipped:
            self.tell(at="unread", id=self.name(report.nodeid), state=report.outcome, **self.what(report))

    def pytest_sessionfinish(self, session, exitstatus):
        self.tell(at="over", code=int(exitstatus))


def main():
    # This file's own folder is first in the list, where "python -m pytest" has the one that we are in.
    sys.path[0] = os.getcwd()
    with open(sys.argv[1], encoding="utf-8") as f:
        only = json.load(f)
    try:
        import pytest
    except ImportError:
        print("pytest is not installed for this Python: " + sys.executable)
        print("Get it with: " + sys.executable + " -m pip install pytest")
        return 4
    args = ["--tb=short", "--color=no", "--continue-on-collection-errors", "--maxfail=0"]
    if only:
        from importlib.util import find_spec

        if find_spec("xdist"):
            args += ["-n", "0"]
        files = []
        for o in only:
            path = o.partition("::")[0]
            if path not in files and os.path.exists(path):
                files.append(path)
        if not files:
            return 5
        args += files
    sys.argv = [sys.argv[0]] + args
    return pytest.main(args, plugins=[Teller(only)])


if __name__ == "__main__":
    sys.exit(int(main()))
