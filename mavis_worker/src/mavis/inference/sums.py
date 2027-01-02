# mavis_worker/src/mavis/inference/sums.py
"""Sums said out loud, worked out exactly: a small model gets
multiplication wrong, and looking a sum up online is slow."""

import ast
import operator
import re

WORDS = [
    (r"\bmultiplied by\b|\btimes\b|×", "*"),
    (r"\bdivided by\b|÷", "/"),
    (r"\bplus\b", "+"),
    (r"\bminus\b", "-"),
    (r"\bto the power of\b", "**"),
]
OPERATORS = {
    ast.Add: operator.add,
    ast.Sub: operator.sub,
    ast.Mult: operator.mul,
    ast.Div: operator.truediv,
    ast.Pow: operator.pow,
}
SUM = re.compile(r"[\d.(][\d.\s()+\-*/]*[\d)]")
SIGNS = {"*": "×", "/": "÷", "**": "^"}


def _value(node: ast.AST) -> float:
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
        return node.value
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        return -_value(node.operand)
    if isinstance(node, ast.BinOp) and type(node.op) in OPERATORS:
        right = _value(node.right)
        # No huge powers: a sum said out loud is small.
        if isinstance(node.op, ast.Pow) and abs(right) > 100:
            raise ValueError("too big")
        return OPERATORS[type(node.op)](_value(node.left), right)
    raise ValueError("not a sum")


def _said(number: float) -> str:
    if float(number).is_integer():
        return f"{int(number):,}"
    return f"{number:,.6g}"


def worked_out(text: str) -> str | None:
    """The sum in what was said, worked out ("28 × 57 = 1,596"), or None."""
    spoken = re.sub(r"(?<=\d),(?=\d{3})", "", text.lower())
    spoken = re.sub(r"(?<=\d)\s*x\s*(?=\d)", " * ", spoken)
    for words, sign in WORDS:
        spoken = re.sub(words, f" {sign} ", spoken)
    for found in SUM.finditer(spoken):
        expression = " ".join(found.group().split())
        if not re.search(r"\d\s*(\*\*|[+\-*/])\s*[\d(]", expression):
            continue
        # 2024-2025, 555-1234, 1/2: a range, a number or a date, not a sum.
        if re.search(r"\d[-/]\d", expression):
            continue
        try:
            result = _value(ast.parse(expression, mode="eval").body)
        except (SyntaxError, ValueError, ZeroDivisionError, OverflowError):
            continue
        shown = expression
        for sign, word in sorted(SIGNS.items(), key=lambda s: -len(s[0])):
            shown = shown.replace(f" {sign} ", f" {word} ")
        return f"{shown} = {_said(result)}"
    return None