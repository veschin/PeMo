"""Fixture orders-service module for llm-docs and unit-tests."""


def total(prices: list[int]) -> int:
    """Return the sum of item prices in minor currency units."""
    return sum(prices)
