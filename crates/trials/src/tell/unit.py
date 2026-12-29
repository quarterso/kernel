"""Runs the tests that Python's own unittest knows, and tells Kernel of each in a line of its own. The first argument
is a file with the tests that are asked for."""
import json
import os
import sys
import time
import unittest

MARK = "\x1equarter "
OUT = None
TOPS = []


def tell(**what):
    lines = (what.get("said") or "").strip("\n").split("\n")
    if len(lines) > 400:
        lines = lines[:100] + ["[%d lines are left out here]" % (len(lines) - 400)] + lines[-300:]
    what["said"] = "\n".join(lines)
    while True:
        data = ("\n" + MARK + json.dumps(what, ensure_ascii=False) + "\n").encode("utf-8", "replace")
        if len(data) < 60000:
            break
        what["said"] = "[the beginning is left out here]\n" + what["said"][len(what["said"]) // 2:]
    while data:
        data = data[os.write(OUT, data):]


def named(test):
    """Its id, its file and its name. A file that could not be read is a test of the loader's own kind."""
    kind = type(test)
    if kind.__module__ == "unittest.loader":
        module = getattr(test, "_testMethodName", "") or test.id()
        path = module.replace(".", os.sep)
        files = [os.path.join(top, path + end) for top in TOPS for end in (".py", os.sep + "__init__.py")]
        return module, relative(next((f for f in files if os.path.isfile(f)), path + ".py")), "the file could not be read" if kind.__name__ == "_FailedTest" else "the whole file"
    name = test.id()
    if kind.__name__ == "_ErrorHolder":
        # "setUpClass (tests.test_a.Sums)"
        what, _, of = name.partition(" (")
        of = of.rstrip(")")
        module = of
        while module and module not in sys.modules:
            module = module.rpartition(".")[0]
        return name, where(module), (of[len(module) + 1:] + " " + what).strip()
    module = kind.__module__
    return name, where(module), name[len(module) + 1:].replace(".", " ") if name.startswith(module + ".") else name


def where(module):
    return relative(getattr(sys.modules.get(module), "__file__", None) or module.replace(".", "/") + ".py")


def relative(f):
    try:
        f = os.path.relpath(f, os.getcwd())
    except ValueError:
        pass
    return f.replace(os.sep, "/")


class Result(unittest.TextTestResult):
    one = None

    def startTest(self, test):
        super().startTest(test)
        name, file, short = named(test)
        self.one = {"id": name, "file": file, "name": short, "state": "passed", "said": "", "place": None}
        self.began = time.time()
        tell(at="begins", **self.one)

    def note(self, test, state, said, err=None, sub=None):
        one = self.one
        if one is None:
            # Of a class or a whole file, outside of any test.
            name, file, short = named(test)
            one = {"id": name, "file": file, "name": short, "state": "passed", "said": "", "place": None}
        if one["state"] != "failed":
            one["state"] = state
        one["said"] += ("\n\n" if one["said"] else "") + (str(sub) + "\n" if sub else "") + said
        tb, own, any_ = err[2] if err else None, None, None
        while tb:
            f = tb.tb_frame.f_code.co_filename
            if "__unittest" not in tb.tb_frame.f_globals:
                any_ = [f, tb.tb_lineno]
                if os.path.abspath(f) == os.path.abspath(one["file"]):
                    own = any_
            tb = tb.tb_next
        one["place"] = one["place"] or own or any_
        if self.one is None:
            tell(at="alone", **one)

    def addFailure(self, test, err):
        super().addFailure(test, err)
        self.note(test, "failed", self.failures[-1][1], err)

    def addError(self, test, err):
        super().addError(test, err)
        self.note(test, "failed", self.errors[-1][1], err)

    def addSkip(self, test, reason):
        super().addSkip(test, reason)
        self.note(test, "skipped", str(reason))

    def addUnexpectedSuccess(self, test):
        super().addUnexpectedSuccess(test)
        self.note(test, "failed", "It passed, and it is marked as one that fails.")

    def addSubTest(self, test, subtest, err):
        many = len(self.failures) + len(self.errors)
        super().addSubTest(test, subtest, err)
        if err is not None and len(self.failures) + len(self.errors) > many:
            last = self.failures if issubclass(err[0], test.failureException) else self.errors
            # Its name without the test's: "(n=3)".
            self.note(test, "failed", last[-1][1], err, subtest._subDescription())

    def stopTest(self, test):
        super().stopTest(test)
        if self.one is not None:
            tell(at="ends", seconds=time.time() - self.began, **self.one)
        self.one = None


def tests(suite):
    for t in suite:
        if isinstance(t, unittest.TestSuite):
            yield from tests(t)
        else:
            yield t


def tops():
    """The folders where imports begin: a folder with tests, or the one above its packages."""
    fits = lambda n: n.endswith(".py") and (n.startswith("test") or n.endswith("_test.py"))
    found = []
    for folder, below, files in os.walk(os.getcwd()):
        below[:] = sorted(d for d in below if d.isidentifier() and d not in ("node_modules", "venv", "env", "target", "build", "dist", "fixtures", "testdata") and not os.path.exists(os.path.join(folder, d, "pyvenv.cfg")))
        if any(fits(f) for f in files):
            top = folder
            while os.path.isfile(os.path.join(top, "__init__.py")) and top != os.getcwd():
                top = os.path.dirname(top)
            if top not in found:
                found.append(top)
    return found


def main():
    global OUT
    OUT = os.dup(1)
    # This file's own folder is first in the list, where "python -m unittest" has the one that we are in.
    sys.path[0] = os.getcwd()
    with open(sys.argv[1], encoding="utf-8") as f:
        only = json.load(f)
    suite, seen = unittest.TestSuite(), set()
    TOPS.extend(tops())
    for top in TOPS:
        for pattern in ("test*.py", "*_test.py"):
            for t in tests(unittest.TestLoader().discover(top, pattern, top)):
                name = named(t)[0]
                # "setUpClass (tests.test_a.Sums)" stands for all tests of the class.
                wanted = not only or any(name == o or name.startswith(o + ".") or (o.endswith(")") and name.startswith(o.partition(" (")[2][:-1] + ".")) for o in only)
                if wanted and t.id() not in seen:
                    seen.add(t.id())
                    suite.addTest(t)
    result = unittest.TextTestRunner(resultclass=Result, buffer=True).run(suite)
    tell(at="over", code=0 if result.wasSuccessful() else 1)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(main())
