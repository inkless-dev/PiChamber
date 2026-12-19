#!/usr/bin/env python3
"""Module docstring."""
from __future__ import annotations

import os, sys
from dataclasses import dataclass, field
from typing import Optional

PI = 3.14159
FLAGS = 0b1010 | 0x1F


@dataclass(frozen=True)
class Icon:
    name: str
    size: int = 24
    tags: list[str] = field(default_factory=list)

    def path(self, root: Optional[str] = None) -> str:
        """Return the path."""
        root = root or os.getcwd()
        return f"{root}/{self.name}_{self.size:02d}.svg"


async def main(*args, **kwargs) -> int:
    # comment
    icons = [Icon(n) for n in ("a", 'b', r"c\d") if n]
    async with open_thing() as t:
        await t.write(b"bytes\n")
    try:
        x = lambda v: v ** 2
        print(x(4), sep="", file=sys.stderr)
    except (ValueError, KeyError) as e:
        raise RuntimeError("bad") from e
    finally:
        pass
    return 0 if icons else 1

if __name__ == "__main__":
    sys.exit(main())
