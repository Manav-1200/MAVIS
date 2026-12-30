# mavis_worker/src/mavis/languages.py
"""The languages MAVIS can hear, and which voice speaks each.

With `[stt] language = "auto"`, Whisper hears which language was spoken;
the model is told to answer in it, and the voice that speaks the answer is
picked here. Codes are Whisper's (ISO 639-1, mostly)."""

import re

# Whisper's languages, by code.
NAMES = {
    "en": "English", "zh": "Chinese", "de": "German", "es": "Spanish", "ru": "Russian",
    "ko": "Korean", "fr": "French", "ja": "Japanese", "pt": "Portuguese", "tr": "Turkish",
    "pl": "Polish", "ca": "Catalan", "nl": "Dutch", "ar": "Arabic", "sv": "Swedish",
    "it": "Italian", "id": "Indonesian", "hi": "Hindi", "fi": "Finnish", "vi": "Vietnamese",
    "he": "Hebrew", "uk": "Ukrainian", "el": "Greek", "ms": "Malay", "cs": "Czech",
    "ro": "Romanian", "da": "Danish", "hu": "Hungarian", "ta": "Tamil", "no": "Norwegian",
    "th": "Thai", "ur": "Urdu", "hr": "Croatian", "bg": "Bulgarian", "lt": "Lithuanian",
    "la": "Latin", "mi": "Maori", "ml": "Malayalam", "cy": "Welsh", "sk": "Slovak",
    "te": "Telugu", "fa": "Persian", "lv": "Latvian", "bn": "Bengali", "sr": "Serbian",
    "az": "Azerbaijani", "sl": "Slovenian", "kn": "Kannada", "et": "Estonian",
    "mk": "Macedonian", "br": "Breton", "eu": "Basque", "is": "Icelandic", "hy": "Armenian",
    "ne": "Nepali", "mn": "Mongolian", "bs": "Bosnian", "kk": "Kazakh", "sq": "Albanian",
    "sw": "Swahili", "gl": "Galician", "mr": "Marathi", "pa": "Punjabi", "si": "Sinhala",
    "km": "Khmer", "sn": "Shona", "yo": "Yoruba", "so": "Somali", "af": "Afrikaans",
    "oc": "Occitan", "ka": "Georgian", "be": "Belarusian", "tg": "Tajik", "sd": "Sindhi",
    "gu": "Gujarati", "am": "Amharic", "yi": "Yiddish", "lo": "Lao", "uz": "Uzbek",
    "fo": "Faroese", "ht": "Haitian Creole", "ps": "Pashto", "tk": "Turkmen",
    "nn": "Norwegian Nynorsk", "mt": "Maltese", "sa": "Sanskrit", "lb": "Luxembourgish",
    "my": "Burmese", "bo": "Tibetan", "tl": "Tagalog", "mg": "Malagasy", "as": "Assamese",
    "tt": "Tatar", "haw": "Hawaiian", "ln": "Lingala", "ha": "Hausa", "ba": "Bashkir",
    "jw": "Javanese", "su": "Sundanese", "yue": "Cantonese",
}  # fmt: skip

# Written in the Latin alphabet; the rest have scripts of their own.
LATIN = {
    "en", "de", "es", "fr", "pt", "tr", "pl", "ca", "nl", "sv", "it", "id", "fi", "vi",
    "ms", "cs", "ro", "da", "hu", "no", "hr", "lt", "la", "mi", "cy", "sk", "lv", "az",
    "sl", "et", "br", "eu", "is", "bs", "sq", "sw", "gl", "sn", "yo", "so", "af", "oc",
    "uz", "fo", "ht", "tk", "nn", "mt", "lb", "tl", "mg", "ln", "ha", "jw", "su", "haw",
}  # fmt: skip

# Kokoro's languages: its language code, and a voice. The rest are Piper's.
# (Kokoro's Japanese and Chinese need extra packages; Piper speaks Chinese.)
KOKORO = {
    "en": ("a", "af_heart"),
    "es": ("e", "ef_dora"),
    "fr": ("f", "ff_siwis"),
    "hi": ("h", "hf_alpha"),
    "it": ("i", "if_sara"),
    "pt": ("p", "pf_dora"),
}

# Common English words that aren't also common in other Latin-script
# languages ("to", "is", "for", "do" are): a text written by MAVIS's own code
# (a safety question, a file list) is English whatever was spoken.
ENGLISH = re.compile(
    r"\b(?:the|you|your|and|that|this|what|with|it|it's|i'm|there|here|don't|will|have)\b",
    re.IGNORECASE,
)


# The English accents Kokoro reads words in.
ACCENTS = {"american": "a", "british": "b"}


def voice_parts(voice: str) -> list[tuple[str, float]]:
    """A voice and its share: "af_heart*0.25+bf_isabella*0.75" mixes two,
    "af_heart" is one."""
    parts = []
    for part in voice.split("+"):
        name, _, share = part.strip().partition("*")
        try:
            parts.append((name.strip(), float(share) if share else 1.0))
        except ValueError:
            parts.append((name.strip(), 1.0))
    return [(n, s) for n, s in parts if n and s > 0] or [("af_heart", 1.0)]


def kokoro_language(voice: str, accent: str = "") -> str:
    """Kokoro's language for English: the chosen accent ([voice_out] accent),
    else the first voice's first letter ("b" for a British one)."""
    if accent in ACCENTS:
        return ACCENTS[accent]
    first = voice_parts(voice)[0][0]
    return first[:1] if first[:1] in ("a", "b") else "a"


def name(code: str | None) -> str:
    return NAMES.get(code or "", code or "")


def script(text: str) -> str:
    """ "latin" when most of a text's letters are Latin, else "other"."""
    letters = [c for c in text if c.isalpha()]
    if not letters:
        return "en"
    latin = sum(c.isascii() or "\u00c0" <= c <= "\u024f" for c in letters) / len(letters)
    return "latin" if latin > 0.8 else "other"


def voice_language(text: str, spoken: str | None) -> str:
    """Which language a text should be spoken in: what was last heard, if
    the text is in it; English otherwise."""
    if not spoken or spoken == "en":
        return "en"
    written = script(text)
    if spoken in LATIN:
        if written != "latin":
            return "en"
        # Two or more common English words: English, written by code.
        return "en" if len(ENGLISH.findall(text)) >= 2 else spoken
    return spoken if written == "other" else "en"


def note(spoken: str | None) -> str:
    """The line in the notes that says which language they spoke."""
    if not spoken or spoken == "en":
        return ""
    language = name(spoken)
    return (
        f"They spoke {language}: answer in {language}. Keep names, commands and what you pass"
        " to functions exactly as they are."
    )