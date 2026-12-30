#!/usr/bin/env bash
set -euo pipefail

# Sync a GitHub Release (or local asset directory) to a CNB.cool mirror repository
# for fast Tencent Cloud CDN downloads in mainland China, and publish a rolling
# `latest/latest.json` manifest compatible with mdrs's desktop & Android updaters.
#
# Required env:
#   CNB_REPO   - e.g. "YouRanxi/dianmo"
#   CNB_TOKEN  - CNB personal access token with repo-contents:rw / release write scope
# Optional env:
#   GH_REPO    - GitHub repo (default: YouRanxi/dianmo)
#   GH_TOKEN   - GitHub token (used when pulling assets from GitHub Release)
#
# Usage:
#   bash scripts/sync-cnb-release.sh <tag> [assets-dir]

TAG="${1:?usage: sync-cnb-release.sh <tag> [assets-dir]}"
ASSETS_DIR="${2:-}"
CNB_REPO="${CNB_REPO:?CNB_REPO env var is required (e.g. YouRanxi/dianmo)}"
CNB_TOKEN="${CNB_TOKEN:?CNB_TOKEN env var is required}"
GH_REPO="${GH_REPO:-YouRanxi/dianmo}"
CNB_API="https://api.cnb.cool"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/dianmo-cnb-sync.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

if [[ -z "$ASSETS_DIR" ]]; then
  ASSETS_DIR="$WORK_DIR/assets"
  mkdir -p "$ASSETS_DIR"
  echo "== Fetching release assets for $TAG from GitHub ($GH_REPO)..."
  gh release download "$TAG" --repo "$GH_REPO" --dir "$ASSETS_DIR" --clobber
fi

RELEASE_BODY="$(gh release view "$TAG" --repo "$GH_REPO" --json body -q .body 2>/dev/null || echo "点墨 ${TAG#v}")"

cnb_ensure_release() {
  local rel_tag="$1"
  local rel_name="$2"
  local rel_body="$3"

  local existing
  existing="$(curl -fsSL \
    -H "Authorization: Bearer $CNB_TOKEN" \
    -H "Accept: application/vnd.cnb.api+json" \
    "$CNB_API/$CNB_REPO/-/releases/tags/$rel_tag" 2>/dev/null || true)"
  local rid=""
  if [[ -n "$existing" ]]; then
    rid="$(printf '%s' "$existing" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("id",""))' 2>/dev/null || true)"
  fi
  if [[ -n "$rid" ]]; then
    echo "$rid"
    return 0
  fi

  local payload
  payload="$(python3 -c 'import json,sys; print(json.dumps({"tag_name":sys.argv[1],"name":sys.argv[2],"body":sys.argv[3],"draft":False,"prerelease":False}))' "$rel_tag" "$rel_name" "$rel_body")"
  local created
  created="$(curl -fsSL -X POST \
    -H "Authorization: Bearer $CNB_TOKEN" \
    -H "Content-Type: application/json" \
    -H "Accept: application/vnd.cnb.api+json" \
    -d "$payload" \
    "$CNB_API/$CNB_REPO/-/releases")"
  rid="$(printf '%s' "$created" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("id",""))')"
  if [[ -z "$rid" ]]; then
    echo "Failed to create CNB release for $rel_tag: $created" >&2
    return 1
  fi
  echo "$rid"
}

cnb_upload_asset() {
  local rid="$1"
  local file_path="$2"
  local file_name
  file_name="$(basename "$file_path")"

  local size
  size="$(wc -c < "$file_path" | tr -d ' ')"
  local req_body
  req_body="$(python3 -c 'import json,sys; print(json.dumps({"name":sys.argv[1],"size":int(sys.argv[2]),"overwrite":True}))' "$file_name" "$size")"

  local resp
  resp="$(curl -fsSL -X POST \
    -H "Authorization: Bearer $CNB_TOKEN" \
    -H "Content-Type: application/json" \
    -H "Accept: application/vnd.cnb.api+json" \
    -d "$req_body" \
    "$CNB_API/$CNB_REPO/-/releases/$rid/asset-upload-url")"

  local upload_url verify_url
  upload_url="$(printf '%s' "$resp" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("upload_url",""))')"
  verify_url="$(printf '%s' "$resp" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("verify_url",""))')"
  if [[ -z "$upload_url" || -z "$verify_url" ]]; then
    echo "Failed to get CNB upload URL for $file_name: $resp" >&2
    return 1
  fi

  echo "  -> uploading $file_name ($size bytes)..."
  curl -fsSL -X PUT --upload-file "$file_path" "$upload_url" >/dev/null
  local verify_sep="?"
  [[ "$verify_url" == *"?"* ]] && verify_sep="&"
  curl -fsSL -X POST -H "Authorization: Bearer $CNB_TOKEN" "${verify_url}${verify_sep}ttl=0" >/dev/null
}

echo "== Ensuring CNB release $TAG on $CNB_REPO..."
REL_ID="$(cnb_ensure_release "$TAG" "点墨 ${TAG#v}" "$RELEASE_BODY")"

shopt -s nullglob
FILES=("$ASSETS_DIR"/*)
shopt -u nullglob
if [[ ${#FILES[@]} -eq 0 ]]; then
  echo "No release assets found in $ASSETS_DIR" >&2
  exit 1
fi

for f in "${FILES[@]}"; do
  [[ -f "$f" ]] || continue
  cnb_upload_asset "$REL_ID" "$f"
done

# Build GitHub-schema-compatible latest.json pointing to CNB CDN URLs + SHA-256 digests.
LATEST_JSON="$WORK_DIR/latest.json"
python3 - "$TAG" "$CNB_REPO" "$RELEASE_BODY" "$ASSETS_DIR" "$LATEST_JSON" <<'PY'
import hashlib, json, os, sys

tag, cnb_repo, body, assets_dir, out_path = sys.argv[1:6]
assets = []
for name in sorted(os.listdir(assets_dir)):
    full = os.path.join(assets_dir, name)
    if not os.path.isfile(full):
        continue
    h = hashlib.sha256()
    with open(full, "rb") as fp:
        for chunk in iter(lambda: fp.read(65536), b""):
            h.update(chunk)
    assets.append({
        "name": name,
        "browser_download_url": f"https://cnb.cool/{cnb_repo}/-/releases/download/{tag}/{name}",
        "digest": f"sha256:{h.hexdigest()}",
    })

manifest = {
    "tag_name": tag,
    "html_url": f"https://cnb.cool/{cnb_repo}/-/releases/tag/{tag}",
    "body": body,
    "assets": assets,
}
with open(out_path, "w", encoding="utf-8") as fp:
    json.dump(manifest, fp, ensure_ascii=False, indent=2)
PY

echo "== Updating rolling latest/latest.json on $CNB_REPO..."
LATEST_ID="$(cnb_ensure_release "latest" "Latest Manifest" "Rolling latest.json manifest for in-app update checks")"
cnb_upload_asset "$LATEST_ID" "$LATEST_JSON"
echo "== CNB sync complete: https://cnb.cool/$CNB_REPO/-/releases/tag/$TAG"
