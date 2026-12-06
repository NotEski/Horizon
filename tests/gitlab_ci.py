"""The GitLab CI configuration as GitLab reads it, for the tests: .gitlab-ci.yml with its local includes, `!reference`
tags resolved and every job's `extends` merged in (hashes deeply, anything else replaced, as GitLab does).

    jobs()          the visible jobs, by name, fully merged
    config()        every top-level key, hidden templates included, merged
    pipeline(vars)  the variables a pipeline with these predefined and pipeline variables has after `workflow:rules`,
                    or None when the workflow makes no pipeline
    runs(job, vars) whether the job is in that pipeline. A `changes:` or `exists:` clause counts as matched: the
                    answer is whether the job *can* run there.
"""
import copy
import functools
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools/ci/vendor/pyyaml-6.0.3.zip"))
import yaml  # noqa: E402

KEYWORDS = {"default", "include", "stages", "variables", "workflow", "image", "services", "cache", "before_script",
            "after_script"}


class Reference(list):
    """`!reference [job, key, ...]`, resolved after loading."""


class Loader(yaml.SafeLoader):
    pass


Loader.add_constructor("!reference", lambda loader, node: Reference(loader.construct_sequence(node)))


def _load(path: Path) -> dict:
    return yaml.load(path.read_text(encoding="utf-8"), Loader=Loader) or {}


def _merge(base, override):
    if isinstance(base, dict) and isinstance(override, dict):
        out = dict(base)
        for key, value in override.items():
            out[key] = _merge(base[key], value) if key in base else value
        return out
    return override


def _resolve(value, raw):
    if isinstance(value, Reference):
        target = raw
        for key in value:
            target = target[key]
        return _resolve(copy.deepcopy(target), raw)
    if isinstance(value, dict):
        return {key: _resolve(item, raw) for key, item in value.items()}
    if isinstance(value, list):
        out = []
        for item in value:
            resolved = _resolve(item, raw)
            # A reference inside a list (script, rules) is spliced in, as GitLab flattens nested lists there.
            out.extend(resolved if isinstance(item, Reference) and isinstance(resolved, list) else [resolved])
        return out
    return value


@functools.cache
def config() -> dict:
    raw = _load(ROOT / ".gitlab-ci.yml")
    for entry in raw.get("include", []):
        raw = {**raw, **_load(ROOT / entry["local"])}

    def merged(name, seen=()):
        job = raw[name]
        parents = job.get("extends", [])
        parents = [parents] if isinstance(parents, str) else parents
        out = {}
        for parent in parents:
            if parent in seen:
                raise ValueError(f"extends loop at {name}")
            out = _merge(out, merged(parent, seen + (name,)))
        return _merge(out, {key: value for key, value in job.items() if key != "extends"})

    return {name: _resolve(merged(name) if isinstance(raw[name], dict) else raw[name], raw) for name in raw}


def jobs() -> dict:
    return {name: job for name, job in config().items()
            if not name.startswith(".") and name not in KEYWORDS and isinstance(job, dict)}


_TOKEN = re.compile(r"""\s*(?:(\$\w+)|"([^"]*)"|'([^']*)'|/((?:\\.|[^/])*)/|(==|!=|=~|!~|&&|\|\||\(|\))|(null))""")


def _tokens(expression: str) -> list:
    out, at = [], 0
    while at < len(expression.rstrip()):
        match = _TOKEN.match(expression, at)
        if not match:
            raise ValueError(f"can't read {expression[at:]!r} in {expression!r}")
        variable, double, single, regex, operator, null = match.groups()
        if variable:
            out.append(("var", variable[1:]))
        elif double is not None or single is not None:
            out.append(("str", double if double is not None else single))
        elif regex is not None:
            out.append(("re", regex))
        elif null:
            out.append(("str", None))
        else:
            out.append(("op", operator))
        at = match.end()
    return out


def matches(expression: str, variables: dict) -> bool:
    """A `rules:if` expression, as GitLab reads it: `&&` before `||`, an undefined variable is null, a bare variable is
    true when set and non-empty."""
    tokens = _tokens(expression)
    at = 0

    def peek():
        return tokens[at] if at < len(tokens) else (None, None)

    def take():
        nonlocal at
        at += 1
        return tokens[at - 1]

    def value(token):
        kind, text = token
        return variables.get(text) if kind == "var" else text

    def comparison():
        if peek() == ("op", "("):
            take()
            result = either()
            assert take() == ("op", ")"), expression
            return result
        left = take()
        kind, operator = peek()
        if kind != "op" or operator not in ("==", "!=", "=~", "!~"):
            return bool(value(left))
        take()
        right = take()
        if operator in ("==", "!="):
            return (value(left) == value(right)) == (operator == "==")
        pattern = right[1] if right[0] == "re" else value(right)
        found = value(left) is not None and re.search(pattern, value(left)) is not None
        return found == (operator == "=~")

    def both():
        result = comparison()
        while peek() == ("op", "&&"):
            take()
            result = comparison() and result
        return result

    def either():
        result = both()
        while peek() == ("op", "||"):
            take()
            result = both() or result
        return result

    result = either()
    assert at == len(tokens), expression
    return result


def _first_rule(rules, variables):
    for rule in rules:
        if "if" not in rule or matches(rule["if"], variables):
            return rule
    return None


def pipeline(predefined: dict, given: dict = None) -> dict:
    given = given or {}
    defaults = {name: (value["value"] if isinstance(value, dict) else value)
                for name, value in config().get("variables", {}).items()}
    variables = {**defaults, **predefined, **given}
    rule = _first_rule(config().get("workflow", {}).get("rules", []), variables)
    if rule is None or rule.get("when") == "never":
        return None
    # Pipeline variables (web, api, schedule, trigger) outrank the workflow's own.
    return {**defaults, **rule.get("variables", {}), **predefined, **given}


def runs(job: dict, variables: dict) -> bool:
    rules = job.get("rules")
    if rules is None:
        return True
    rule = _first_rule(rules, {**job.get("variables", {}), **variables})
    return rule is not None and rule.get("when") != "never"
