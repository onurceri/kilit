"""Sends one request with DEMO_API_KEY through the named package. For run.sh."""

import asyncio
import os
import sys

KEY = os.environ["DEMO_API_KEY"]
BASE = "https://api.example.com/v1"
HEADERS = {"Authorization": f"Bearer {KEY}"}


def with_urllib():
    from urllib.request import Request, urlopen

    return urlopen(Request(f"{BASE}/whoami", headers=HEADERS)).read()


def with_requests():
    import requests

    answer = requests.get(f"{BASE}/whoami", headers=HEADERS)
    answer.raise_for_status()
    return answer.text


def with_httpx():
    import httpx

    return httpx.get(f"{BASE}/whoami", headers=HEADERS).raise_for_status().text


def with_openai():
    import openai

    return openai.OpenAI(api_key=KEY, base_url=BASE, max_retries=0).models.with_raw_response.list().text


def with_aiohttp(**options):
    import aiohttp

    async def get():
        async with aiohttp.ClientSession(raise_for_status=True, **options) as session:
            async with session.get(f"{BASE}/whoami", headers=HEADERS) as answer:
                return await answer.text()

    return asyncio.run(get())


clients = {
    "urllib": with_urllib,
    "requests": with_requests,
    "httpx": with_httpx,
    "openai": with_openai,
    "aiohttp": with_aiohttp,
    "aiohttp-trust-env": lambda: with_aiohttp(trust_env=True),
}
print(clients[sys.argv[1]]())
