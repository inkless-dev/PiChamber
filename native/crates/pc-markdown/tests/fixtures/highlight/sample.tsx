import React, { useState } from "react";

type Props = { title: string; items?: readonly string[] };

export function List({ title, items = [] }: Props) {
  const [open, setOpen] = useState<boolean>(false);
  const cls = open ? "list open" : `list ${title.length > 3 ? "long" : ""}`;
  return (
    <section className={cls} data-count={items.length} aria-hidden>
      <h2 onClick={() => setOpen((o) => !o)}>{title}</h2>
      {/* items */}
      {open && (
        <ul>
          {items.map((it, i) => (
            <li key={i} style={{ color: "red", fontWeight: 600 }}>
              {it} &amp; more
            </li>
          ))}
        </ul>
      )}
      <Foo.Bar<string> value="x" />
    </section>
  );
}

const generic = <T,>(x: T): T => x;
export default React.memo(List);
