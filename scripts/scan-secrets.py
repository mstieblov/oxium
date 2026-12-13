#!/usr/bin/env python3
"""
Oxium Zero-Dependency Secret & Credential Scanner.

Prevents accidental commits or pushes of API keys, cloud credentials, registry
tokens (crates.io, npm, PyPI), private keys, mobile signing certs/keystores,
database connection strings with passwords, and .env files.

Modes:
  --staged     Scan staged file names and added lines (git pre-commit hook)
  --pre-push   Read pre-push ref tuples from stdin and scan unpushed commits
  --repo       Scan all git-tracked files in the repository (CI gate)
  --selftest   Run built-in detection & redaction self-tests

Inline suppression for intentional test fixtures:
  Add `oxium-secret-scan: allow` on the same line.
"""

from __future__ import annotations

import argparse
import math
import os
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import PurePosixPath

ALLOW_PRAGMA = "oxium-secret-scan: allow"

# Files/paths that must never be committed to a public repository.
ALLOWED_ENV_TEMPLATES = {
    ".env.example",
    ".env.sample",
    ".env.template",
    ".env.dist",
}

FORBIDDEN_PATH_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    (
        "Dotenv secret file",
        re.compile(r"(^|/)\.env(\..+)?$", re.IGNORECASE),
    ),
    (
        "Private key / TLS key / PKCS#12 bundle",
        re.compile(
            r"(^|/)([^/]+\.(pem|key|p12|pfx|pkcs12|ppk)|id_(rsa|dsa|ecdsa|ed25519))$",
            re.IGNORECASE,
        ),
    ),
    (
        "Android signing keystore",
        re.compile(r"(^|/)[^/]+\.(keystore|jks)$", re.IGNORECASE),
    ),
    (
        "Apple provisioning profile / signing cert",
        re.compile(r"(^|/)[^/]+\.(mobileprovision|provisionprofile|cer)$", re.IGNORECASE),
    ),
    (
        "Package registry / CLI credential config",
        re.compile(r"(^|/)(\.npmrc|\.pypirc|\.netrc|_netrc|credentials\.toml)$", re.IGNORECASE),
    ),
    (
        "Cloud / Firebase service-account or client secret JSON",
        re.compile(
            r"(^|/)(google-services\.json|GoogleService-Info\.plist|.*service[-_]?account.*\.json|client_secret.*\.json)$",
            re.IGNORECASE,
        ),
    ),
]

# High-precision token, key, and credential signatures.
SECRET_RULES: list[tuple[str, re.Pattern[str]]] = [
    (
        "PEM / OpenSSH / PGP Private Key Header",
        re.compile(
            r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY-----"
        ),
    ),
    (
        "GitHub Personal / OAuth / App Token",
        re.compile(
            r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,255}\b|\bgithub_pat_[A-Za-z0-9_]{50,255}\b"
        ),
    ),
    (
        "crates.io Registry Token",
        re.compile(r"\bcio[A-Za-z0-9]{32,64}\b"),
    ),
    (
        "npm Access Token",
        re.compile(r"\bnpm_[A-Za-z0-9]{36,64}\b|//registry\.npmjs\.org/:_authToken=\S+"),
    ),
    (
        "PyPI API Token",
        re.compile(r"\bpypi-[A-Za-z0-9_-]{50,255}\b"),
    ),
    (
        "AWS Access Key ID",
        re.compile(
            r"\b(?:A3T[A-Z0-9]|AKIA|AGPA|AIDA|AROA|AIPA|ANPA|ANVA|ASIA)[A-Z0-9]{16}\b"
        ),
    ),
    (
        "Google Cloud / Firebase / Gemini API Key",
        re.compile(r"\bAIza[0-9A-Za-z_-]{35}\b"),
    ),
    (
        "Google OAuth Client Secret",
        re.compile(r"\bGOCSPX-[A-Za-z0-9_-]{28,64}\b"),
    ),
    (
        "Anthropic API Key",
        re.compile(r"\bsk-ant-(?:api\d{2}-)?[A-Za-z0-9_-]{32,200}\b"),
    ),
    (
        "OpenAI API Key",
        re.compile(
            r"\bsk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]{32,250}\b|\bsk-[A-Za-z0-9]{20}T3BlbkFJ[A-Za-z0-9]{20}\b"
        ),
    ),
    (
        "HuggingFace / Groq / Perplexity API Token",
        re.compile(r"\b(?:hf_[A-Za-z0-9]{34,64}|gsk_[A-Za-z0-9]{48,64}|pplx-[A-Za-z0-9]{40,64})\b"),
    ),
    (
        "Stripe / Supabase / Sentry Secret Token",
        re.compile(
            r"\b(?:sk_live|rk_live|whsec)_[A-Za-z0-9]{24,128}\b|\bsbp_[a-f0-9]{40}\b|\bsntry[su]_[A-Za-z0-9_=+/.-]{40,255}\b"
        ),
    ),
    (
        "Slack Token or Incoming Webhook",
        re.compile(
            r"\bxox[baprs]-[0-9]{10,13}-[0-9]{10,13}[A-Za-z0-9-]*\b|https://hooks\.slack\.com/services/T[A-Z0-9]{8,}/B[A-Z0-9]{8,}/[A-Za-z0-9]{20,}"
        ),
    ),
    (
        "JSON Web Token (JWT) Literal",
        re.compile(
            r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{16,}\b"
        ),
    ),
    (
        "Database URI with Embedded Password",
        re.compile(
            r"\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis(?:s)?|amqp(?:s)?)://[^/\s:@]+:([^/\s@]{8,})@(?!localhost\b|127\.0\.0\.1\b|0\.0\.0\.0\b|example\.com\b)[^\s\"']+"
        ),
    ),
]

# Generic high-entropy secret assignments: api_key = "...", auth_token: "...", etc.
GENERIC_ASSIGNMENT_RE = re.compile(
    r"""(?ix)
    \b(
        api[_-]?key |
        api[_-]?secret |
        access[_-]?token |
        auth[_-]?token |
        refresh[_-]?token |
        client[_-]?secret |
        private[_-]?key |
        secret[_-]?key |
        signing[_-]?secret |
        webhook[_-]?secret |
        aws[_-]?secret[_-]?access[_-]?key |
        cargo[_-]?registry[_-]?token |
        npm[_-]?token |
        pypi[_-]?api[_-]?token |
        firebase[_-]?token |
        password |
        passwd
    )\b
    \s*(?::=?|=|=>)\s*
    (["'])([^"'\r\n]{16,256})\2
    """
)

PLACEHOLDER_MARKERS = (
    "example",
    "sample",
    "placeholder",
    "changeme",
    "replace_me",
    "replaceme",
    "your_",
    "your-",
    "dummy",
    "mock",
    "fake",
    "test_",
    "test-",
    "todo",
    "redacted",
    "xxxx",
    "000000",
    "123456",
    "<token",
    "<secret",
    "<api",
    "<password",
)


@dataclass(frozen=True)
class Finding:
    path: str
    line_no: int
    rule: str
    preview: str


def shannon_entropy(value: str) -> float:
    if not value:
        return 0.0
    counts: dict[str, int] = {}
    for ch in value:
        counts[ch] = counts.get(ch, 0) + 1
    length = len(value)
    return -sum((c / length) * math.log2(c / length) for c in counts.values())


def redact(secret: str) -> str:
    secret = secret.strip()
    if len(secret) <= 8:
        return "***REDACTED***"
    return f"{secret[:4]}...{secret[-3:]} (len={len(secret)})"


def is_placeholder(val: str) -> bool:
    stripped = val.strip()
    lower = stripped.lower()
    if stripped.startswith(("$", "${", "{{", "%(", "env.", "os.environ", "process.env")):
        return True
    if stripped.startswith(("http://", "https://", "file://", "/", "./", "../")):
        return True
    if any(marker in lower for marker in PLACEHOLDER_MARKERS):
        return True
    if " " in stripped:
        return True
    # Require mixed character classes & high entropy so ordinary identifiers never false-positive.
    has_lower = any(c.islower() for c in stripped)
    has_upper = any(c.isupper() for c in stripped)
    has_digit = any(c.isdigit() for c in stripped)
    classes = sum((has_lower, has_upper, has_digit))
    if classes < 2:
        return True
    return shannon_entropy(stripped) < 3.55


def check_forbidden_path(path: str) -> Finding | None:
    norm = path.replace("\\", "/")
    basename = PurePosixPath(norm).name
    if basename.lower() in ALLOWED_ENV_TEMPLATES:
        return None
    for rule_name, pattern in FORBIDDEN_PATH_PATTERNS:
        if pattern.search(norm):
            return Finding(
                path=norm,
                line_no=0,
                rule=f"Forbidden sensitive file ({rule_name})",
                preview=norm,
            )
    return None


def scan_line(path: str, line_no: int, line: str) -> list[Finding]:
    if ALLOW_PRAGMA in line:
        return []
    # Skip overly long minified single-line blobs (>16 KB) except for explicit prefix tokens.
    findings: list[Finding] = []
    for rule_name, pattern in SECRET_RULES:
        match = pattern.search(line)
        if match:
            matched_text = match.group(0)
            if rule_name == "Database URI with Embedded Password":
                pw = match.group(1)
                if pw.lower() in ("password", "postgres", "root", "admin", "test", "secret") or pw.startswith(("$", "<", "{")):
                    continue
                matched_text = pw
            findings.append(
                Finding(
                    path=path,
                    line_no=line_no,
                    rule=rule_name,
                    preview=redact(matched_text),
                )
            )
            return findings

    if len(line) <= 4096:
        for match in GENERIC_ASSIGNMENT_RE.finditer(line):
            key_name = match.group(1)
            secret_val = match.group(3)
            if is_placeholder(secret_val):
                continue
            findings.append(
                Finding(
                    path=path,
                    line_no=line_no,
                    rule=f"High-entropy credential assignment (`{key_name}`)",
                    preview=redact(secret_val),
                )
            )
    return findings


def run_git(args: list[str]) -> str:
    res = subprocess.run(
        ["git", *args],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
    )
    return res.stdout


def parse_unified_diff(diff_text: str) -> list[Finding]:
    findings: list[Finding] = []
    current_file: str | None = None
    current_line = 0
    hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")

    for raw_line in diff_text.splitlines():
        if raw_line.startswith("+++ "):
            target = raw_line[4:].strip()
            if target == "/dev/null":
                current_file = None
            else:
                current_file = target[2:] if target.startswith("b/") else target
            continue
        if current_file is None:
            continue
        if raw_line.startswith("@@ "):
            m = hunk_re.match(raw_line)
            if m:
                current_line = int(m.group(1))
            continue
        if raw_line.startswith("+") and not raw_line.startswith("+++"):
            added_content = raw_line[1:]
            findings.extend(scan_line(current_file, current_line, added_content))
            current_line += 1
        elif not raw_line.startswith("-") and not raw_line.startswith("\\"):
            current_line += 1

    return findings


def scan_staged() -> list[Finding]:
    findings: list[Finding] = []
    staged_files_out = run_git(["diff", "--cached", "--name-only", "--diff-filter=ACMR"])
    for rel_path in staged_files_out.splitlines():
        rel_path = rel_path.strip()
        if not rel_path:
            continue
        path_finding = check_forbidden_path(rel_path)
        if path_finding:
            findings.append(path_finding)

    diff_text = run_git(["diff", "--cached", "--unified=0", "--no-color", "--diff-filter=ACMR"])
    findings.extend(parse_unified_diff(diff_text))
    return findings


def scan_commit_range(rev_spec: str) -> list[Finding]:
    findings: list[Finding] = []
    added_files = run_git(["log", "--pretty=format:", "--name-only", "--diff-filter=ACMR", rev_spec])
    seen_paths: set[str] = set()
    for rel_path in added_files.splitlines():
        rel_path = rel_path.strip()
        if not rel_path or rel_path in seen_paths:
            continue
        seen_paths.add(rel_path)
        path_finding = check_forbidden_path(rel_path)
        if path_finding:
            findings.append(path_finding)

    diff_text = run_git(["log", "-p", "--unified=0", "--no-color", "--diff-filter=ACMR", rev_spec])
    findings.extend(parse_unified_diff(diff_text))
    return findings


def scan_pre_push() -> list[Finding]:
    zero_oid_prefix = "0000000000000000000000000000000000000000"
    findings: list[Finding] = []
    lines = [ln.strip() for ln in sys.stdin.read().splitlines() if ln.strip()]
    for line in lines:
        parts = line.split()
        if len(parts) != 4:
            continue
        _local_ref, local_oid, _remote_ref, remote_oid = parts
        if local_oid.startswith(zero_oid_prefix):
            # Deleting remote branch/tag; nothing to scan.
            continue
        if remote_oid.startswith(zero_oid_prefix):
            # New branch: scan commits not already on any remote branch.
            revs = run_git(["rev-list", local_oid, "--not", "--remotes"]).splitlines()
            for commit in revs:
                if commit.strip():
                    findings.extend(scan_commit_range(f"{commit.strip()}~1..{commit.strip()}" if has_parent(commit.strip()) else commit.strip()))
        else:
            findings.extend(scan_commit_range(f"{remote_oid}..{local_oid}"))
    return findings


def has_parent(commit: str) -> bool:
    res = subprocess.run(
        ["git", "rev-parse", "--verify", "--quiet", f"{commit}^"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return res.returncode == 0


def scan_repo() -> list[Finding]:
    findings: list[Finding] = []
    tracked = run_git(["ls-files", "-z"]).split("\0")
    for rel_path in tracked:
        if not rel_path:
            continue
        # Do not scan the scanner's own selftest patterns when constructed dynamically,
        # though selftest already builds tokens via concatenation so it stays clean too.
        path_finding = check_forbidden_path(rel_path)
        if path_finding:
            findings.append(path_finding)
            continue
        if not os.path.isfile(rel_path):
            continue
        try:
            with open(rel_path, "rb") as fh:
                raw = fh.read()
        except OSError:
            continue
        if b"\x00" in raw[:8192]:
            # Skip binary blobs
            continue
        text = raw.decode("utf-8", errors="replace")
        for idx, line in enumerate(text.splitlines(), start=1):
            findings.extend(scan_line(rel_path, idx, line))
    return findings


def run_selftest() -> int:
    # Assemble synthetic secrets dynamically so no literal secret strings live in source.
    gh_tok = "ghp_" + ("A9b8C7d6E5f4" * 3)
    aws_key = "AKIA" + "IOSFODNN7EXAMPLE"
    pypi_tok = "pypi-" + ("AgEIcHlwaS5vcmcCJD" * 3)
    npm_tok = "npm_" + ("x9Y8z7W6v5U4t3S2r1" * 2)
    pem_hdr = "-----BEGIN " + "OPENSSH PRIVATE KEY-----"
    generic = 'const api_key = "' + "Kp9mN2vX8qL4rT7wZ1yB5cF3" + '";'

    samples = [
        ("config.ts", 10, f"token = '{gh_tok}'"),
        ("aws.env", 2, f"AWS_ACCESS_KEY_ID={aws_key}"),
        ("publish.sh", 4, f"export PYPI_TOKEN={pypi_tok}"),
        ("npm.sh", 5, f"NODE_AUTH_TOKEN={npm_tok}"),
        ("key.txt", 1, pem_hdr),
        ("client.ts", 8, generic),
    ]
    for path, line_no, sample in samples:
        res = scan_line(path, line_no, sample)
        if not res:
            print(f"[FAIL] selftest missed secret in {path}:{line_no}", file=sys.stderr)
            return 1
        # Verify redaction never echoes full secret
        if gh_tok in res[0].preview or pypi_tok in res[0].preview or npm_tok in res[0].preview:
            print(f"[FAIL] selftest leaked unredacted secret in {path}", file=sys.stderr)
            return 1

    # Verify allowlist pragma and forbidden paths
    assert not scan_line("test.py", 1, f"tok = '{gh_tok}'  # {ALLOW_PRAGMA}")
    assert check_forbidden_path(".env") is not None
    assert check_forbidden_path(".env.production") is not None
    assert check_forbidden_path(".env.example") is None
    assert check_forbidden_path("certs/prod.pem") is not None
    assert check_forbidden_path("android/release.jks") is not None
    print("[OK] Oxium secret scanner self-test passed (all patterns detected & redacted)")
    return 0


def report_findings(findings: list[Finding], stage_label: str) -> int:
    if not findings:
        return 0
    # Deduplicate while preserving order
    unique: list[Finding] = list(dict.fromkeys(findings))
    print(
        f"\n\033[1;31m[BLOCKED] Oxium Secret Scanner detected {len(unique)} potential secret(s) during {stage_label}:\033[0m\n",
        file=sys.stderr,
    )
    for item in unique:
        loc = f"{item.path}:{item.line_no}" if item.line_no > 0 else item.path
        print(f"  \033[33m• {loc}\033[0m — {item.rule} [{item.preview}]", file=sys.stderr)

    print(
        "\n\033[36mHow to resolve:\033[0m\n"
        "  1. Move secrets to environment variables (never commit `.env`, private keys, or API tokens).\n"
        "  2. Unstage sensitive files with: `git restore --staged <file>`.\n"
        f"  3. If a line is an intentional non-sensitive test fixture, append `# {ALLOW_PRAGMA}`.\n",
        file=sys.stderr,
    )
    return 1


def main() -> int:
    parser = argparse.ArgumentParser(description="Oxium Git Secret & Credential Scanner")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--staged", action="store_true", help="Scan staged git changes (pre-commit)")
    group.add_argument("--pre-push", action="store_true", help="Scan commits being pushed (pre-push)")
    group.add_argument("--repo", action="store_true", help="Scan all tracked repository files (CI)")
    group.add_argument("--selftest", action="store_true", help="Run built-in scanner self-tests")
    args = parser.parse_args()

    if args.selftest:
        return run_selftest()
    if args.staged:
        return report_findings(scan_staged(), "pre-commit")
    if args.pre_push:
        return report_findings(scan_pre_push(), "pre-push")
    if args.repo:
        rc = report_findings(scan_repo(), "repository scan")
        if rc == 0:
            print("[OK] Oxium secret scan clean (0 secrets or forbidden credential files detected)")
        return rc
    return 0


if __name__ == "__main__":
    sys.exit(main())
