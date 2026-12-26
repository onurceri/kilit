#!/usr/bin/env bash
# Tries real HTTP clients against the pretend service of `cargo run -p kilit --example demo`,
# which has to run already with this KILIT_DIR and a key named DEMO_API_KEY for this project.
# Prints one line per client. Needs Node, curl, and uv for the Python packages.
set -uo pipefail
cd "$(dirname "$0")"
: "${KILIT_DIR:?start the demo and set KILIT_DIR first}"
kilit=${KILIT:-kilit}
python=(uv run --quiet --no-project --with requests==2.32.5 --with httpx==0.28.1 --with openai==2.8.1 --with aiohttp==3.13.2 python)
"${python[@]}" -c 'import requests, httpx, openai, aiohttp' || exit 1

try() { # name, expected (works or refused), command...
  local name=$1 expected=$2 got; shift 2
  if timeout 20 "$kilit" run -- "$@" >out.log 2>&1; then got=works; else got=refused; fi
  printf '%-4s %-34s %-8s %s\n' "$([ $got = "$expected" ] && echo ok || echo BAD)" "$name" "$got" "$(tail -1 out.log | cut -c1-110)"
}
url=https://api.example.com/v1/whoami
try "Node $(node -v) fetch" works node -e "fetch('$url',{headers:{Authorization:'Bearer '+process.env.DEMO_API_KEY}}).then(async r=>{console.log(await r.text());process.exit(r.ok?0:1)})"
try "$(curl -V | head -1 | cut -d' ' -f1,2)" works sh -c "curl -sS --fail-with-body -H \"X-Api-Key: \$DEMO_API_KEY\" $url"
for client in urllib requests httpx openai aiohttp-trust-env; do try "Python $client" works "${python[@]}" client.py $client; done
try "Python aiohttp, as it is" refused "${python[@]}" client.py aiohttp
try "curl, key in the address" refused sh -c "curl -sS --fail-with-body \"$url?key=\$DEMO_API_KEY\""
try "curl, Basic auth" refused sh -c "curl -sS --fail-with-body -u \"user:\$DEMO_API_KEY\" $url"
rm -f out.log
