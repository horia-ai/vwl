#!/usr/bin/env python3
"""The public README shows only public wording, the Adobe render only Adobe wording."""
import os, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
readme = open(os.path.join(ROOT, "README.md")).read()


def render(dist, text=readme):
    return subprocess.run([sys.executable, os.path.join(HERE, "render-readme.py"), dist], input=text, capture_output=True, text=True, check=True).stdout


pub = render("external")
assert pub == readme, "external render must be the README unchanged"
for banned in ("@aep", "artifactory", "Adobe-Experience-Platform", "npm-aep"):
    assert banned not in pub, f"public README mentions Adobe wording: {banned}"
assert "@horia-ai/vwl" in pub and "horia-ai/vwl Issues" in pub

ad = render("internal")
for banned in ("@horia-ai", "horia-ai/vwl", "horia-ai.github.io", "orgs/horia-ai", "dist:"):
    assert banned not in ad, f"Adobe README still has public wording: {banned}"
assert "npx @aep/vwl setup" in ad and "npm config set @aep:registry https://artifactory.corp.adobe.com" in ad
assert "Adobe-Experience-Platform/vwl Issues" in ad
assert "Copyright &copy; 2026 horia-ai / Alex Trifan" in ad, "the copyright holder is not a distribution word"
assert render("internal", ad) == ad, "render must be idempotent"
print("render-readme: all checks passed")
