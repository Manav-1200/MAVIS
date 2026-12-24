# mavis_worker/src/mavis/web.py
"""Looking things up on the internet, only when a request needs it: a web
search, the top pages read, and where the user is from their connection.
Standard library only; nothing is fetched unless asked."""

from __future__ import annotations

import json
import re
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from html.parser import HTMLParser
from pathlib import Path

from mavis.core.paths import DATA_DIR

# Sites refuse requests that don't look like a browser.
AGENT = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0"
TIMEOUT = 6
RESULTS = 5
PAGES = 2
# What the model reads: the work model's context is small.
PAGE_CHARS = 900
TOTAL_CHARS = 2400
LOCATION_FILE = DATA_DIR / "location.json"
# Where they are is checked again after this long, at the next look-up.
LOCATION_AGE = 6 * 3600


def _get(url: str, data: bytes | None = None) -> str:
    request = urllib.request.Request(url, data=data, headers={"User-Agent": AGENT})
    with urllib.request.urlopen(request, timeout=TIMEOUT) as response:
        charset = response.headers.get_content_charset() or "utf-8"
        return response.read(2_000_000).decode(charset, errors="replace")


class _Results(HTMLParser):
    """Titles, links and snippets from DuckDuckGo's plain HTML pages."""

    def __init__(self) -> None:
        super().__init__()
        self.found: list[dict[str, str]] = []
        self._in: str | None = None

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        kind = a.get("class") or ""
        if tag == "a" and ("result__a" in kind or "result-link" in kind):
            self.found.append({"title": "", "url": _real_url(a.get("href") or ""), "snippet": ""})
            self._in = "title"
        elif "result__snippet" in kind or "result-snippet" in kind:
            self._in = "snippet" if self.found else None

    def handle_endtag(self, tag):
        if tag in ("a", "td") and self._in:
            self._in = None

    def handle_data(self, data):
        if self._in and self.found:
            self.found[-1][self._in] += data


def _real_url(href: str) -> str:
    """DuckDuckGo's redirect ("//duckduckgo.com/l/?uddg=…") to the page itself."""
    if href.startswith("//"):
        href = "https:" + href
    query = urllib.parse.urlparse(href).query
    target = urllib.parse.parse_qs(query).get("uddg")
    return target[0] if target else href


def parse_results(html: str) -> list[dict[str, str]]:
    parser = _Results()
    parser.feed(html)
    results = []
    for r in parser.found:
        r = {k: " ".join(v.split()) for k, v in r.items()}
        # Adverts go through DuckDuckGo's own ad links.
        if r["url"].startswith("http") and "duckduckgo.com/y.js" not in r["url"]:
            results.append(r)
    return results[:RESULTS]


def search(query: str) -> list[dict[str, str]]:
    data = urllib.parse.urlencode({"q": query}).encode()
    for url in ("https://html.duckduckgo.com/html/", "https://lite.duckduckgo.com/lite/"):
        try:
            found = parse_results(_get(url, data))
        except OSError:
            continue
        if found:
            return found
    return []


SKIPPED = frozenset(
    {"script", "style", "noscript", "nav", "footer", "header", "svg", "form", "aside"}
)


class _Text(HTMLParser):
    """A page's readable text: no scripts, styles, menus or footers."""

    def __init__(self) -> None:
        super().__init__()
        self.parts: list[str] = []
        self._skipping = 0

    def handle_starttag(self, tag, attrs):
        if tag in SKIPPED:
            self._skipping += 1

    def handle_endtag(self, tag):
        if tag in SKIPPED and self._skipping:
            self._skipping -= 1

    def handle_data(self, data):
        text = " ".join(data.split())
        if not self._skipping and len(text) > 1:
            self.parts.append(text)


def page_text(html: str, query: str, limit: int = PAGE_CHARS) -> str:
    """The parts of a page that share the most words with the query, in
    page order, up to `limit` characters."""
    parser = _Text()
    parser.feed(html)
    words = {w for w in re.findall(r"\w+", query.lower()) if len(w) > 2}
    lines = [p for p in parser.parts if len(p) > 25]
    scored = sorted(
        range(len(lines)),
        key=lambda i: -len(words & set(re.findall(r"\w+", lines[i].lower()))),
    )
    kept, size = set(), 0
    for i in scored:
        if size + len(lines[i]) > limit:
            continue
        kept.add(i)
        size += len(lines[i]) + 1
    return " ".join(lines[i] for i in sorted(kept))


def _read(url: str, query: str) -> str:
    try:
        return page_text(_get(url), query)
    except (OSError, ValueError):
        return ""


def location(refresh: bool = False) -> dict[str, str] | None:
    """Where the user is, from their internet connection: city, region,
    country and currency. Kept on disk; fetched again only when asked for
    and older than LOCATION_AGE."""
    saved = known_location()
    try:
        age = time.time() - float(saved.get("at", 0)) if saved else LOCATION_AGE
    except (TypeError, ValueError):
        age = LOCATION_AGE
    if saved and not refresh and age < LOCATION_AGE:
        return saved
    for url, read in (
        ("https://ipapi.co/json/", _ipapi),
        ("https://ipinfo.io/json", _ipinfo),
    ):
        try:
            found = read(json.loads(_get(url)))
        except (OSError, ValueError):
            continue
        if found.get("city") or found.get("country"):
            found["at"] = str(time.time())
            try:
                LOCATION_FILE.parent.mkdir(parents=True, exist_ok=True)
                LOCATION_FILE.write_text(json.dumps(found))
            except OSError:
                pass
            return found
    return saved


def _ipapi(d: dict) -> dict[str, str]:
    return {
        "city": d.get("city") or "",
        "region": d.get("region") or "",
        "country": d.get("country_name") or "",
        "currency": d.get("currency") or "",
    }


def _ipinfo(d: dict) -> dict[str, str]:
    return {
        "city": d.get("city") or "",
        "region": d.get("region") or "",
        "country": d.get("country") or "",
        "currency": "",
    }


def known_location() -> dict[str, str] | None:
    """The location last found, without going online. A file that isn't
    one (edited, or cut short) counts as none."""
    try:
        found = json.loads(Path(LOCATION_FILE).read_text())
    except (OSError, ValueError):
        return None
    return found if isinstance(found, dict) else None


def describe(place: dict[str, str] | None) -> str:
    if not place:
        return ""
    where = ", ".join(
        dict.fromkeys(p for p in (place.get(k) for k in ("city", "region", "country")) if p)
    )
    money = f" Prices there are in {place['currency']}." if place.get("currency") else ""
    return f"Where they are, from their internet connection: {where}.{money}"


def look_up(query: str) -> dict[str, str]:
    """Search, read the top pages, and say where they are: the text the
    model answers from, or an error."""
    started = time.perf_counter()
    with ThreadPoolExecutor(max_workers=PAGES + 1) as pool:
        place = pool.submit(location)
        results = search(query)
        pages = [pool.submit(_read, r["url"], query) for r in results[:PAGES]]
        texts = [p.result() for p in pages]
        where = describe(place.result())
    print(
        f"[web] Searched ({len(query.split())} words): {len(results)} results, "
        f"{sum(1 for t in texts if t)} pages read in {time.perf_counter() - started:.1f}s",
        flush=True,
    )
    if not results:
        return {"error": "the search found nothing or couldn't be reached", "location": where}
    lines = []
    for i, r in enumerate(results, 1):
        site = urllib.parse.urlparse(r["url"]).netloc.removeprefix("www.")
        lines.append(f"{i}. {r['title']} ({site}): {r['snippet']}")
    for r, text in zip(results, texts, strict=False):
        if text:
            site = urllib.parse.urlparse(r["url"]).netloc.removeprefix("www.")
            lines.append(f"From {site}: {text}")
    return {"text": "\n".join(lines)[:TOTAL_CHARS], "location": where}