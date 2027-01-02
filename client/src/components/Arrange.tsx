// A list you arrange: pinned ones on top, everyone else under them, each part with its own
// sort. Drag ≡ to move one (the part then keeps your order). Used by Friends and quick dial.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { arrange, loadLists, moved, sorted, useLists, type ListName, type Sort, type Sortable } from "../lists";
import { openMenu } from "../ui";
import { Icon } from "./common";

const REST: Record<ListName, Sort> = { friends: "online", parties: "name", dial: "used" };
const SORTS: [Sort, string][] = [["custom", "My order"], ["name", "Name"], ["used", "Most used"], ["online", "Online first"]];

export interface RowTools {
  /** the ≡ to drag by (nothing while searching) */
  handle: ReactNode;
  /** the ⋯ button's menu, with Move up and Move down after `first` */
  menu: (e: React.MouseEvent, first: MenuItem[], rest: MenuItem[]) => void;
  dragging: boolean;
}
type MenuItem = { label: string; onClick?: () => void; danger?: boolean; separator?: boolean };

export function Arranged<T extends Sortable>({ list, items, pinned, pinOrder, savePinOrder, query, show, row }: {
  list: ListName;
  items: T[];
  pinned: (x: T) => boolean;
  pinOrder: string[];
  savePinOrder: (ids: string[]) => void;
  query: string;
  /** which ones are on screen (a filter) */
  show?: (x: T) => boolean;
  row: (x: T, tools: RowTools) => ReactNode;
}) {
  const prefs = useLists((l) => l[list]);
  useEffect(() => {
    loadLists();
  }, []);
  const q = query.trim().toLowerCase();
  const visible = (x: T) => (!show || show(x)) && x.name.toLowerCase().includes(q);
  const pins = sorted(items.filter(pinned), prefs.sort_pins ?? "custom", pinOrder);
  const rest = sorted(items.filter((x) => !pinned(x)), prefs.sort_rest ?? REST[list], prefs.order);
  const part = (all: T[], isPins: boolean) => {
    const save = (ids: string[], sort: Sort) => {
      if (isPins) {
        if (sort === "custom") savePinOrder(ids);
        arrange(list, { sort_pins: sort });
      } else arrange(list, sort === "custom" ? { order: ids, sort_rest: sort } : { sort_rest: sort });
    };
    return (
      <Part
        key={isPins ? "pins" : "rest"}
        title={isPins ? "📌 Pinned" : pins.length ? "Everyone else" : "All"}
        sort={isPins ? prefs.sort_pins ?? "custom" : prefs.sort_rest ?? REST[list]}
        all={all}
        shown={all.filter(visible)}
        still={!!q}
        save={save}
        row={row}
      />
    );
  };
  return (
    <>
      {pins.some(visible) && part(pins, true)}
      {rest.some(visible) && part(rest, false)}
      {q && !items.some(visible) && <p className="muted small pad">Nobody by that name here.</p>}
    </>
  );
}

function Part<T extends Sortable>({ title, sort, all, shown, still, save, row }: {
  title: string;
  sort: Sort;
  all: T[];
  shown: T[];
  still: boolean;
  save: (ids: string[], sort: Sort) => void;
  row: (x: T, tools: RowTools) => ReactNode;
}) {
  const box = useRef<HTMLDivElement>(null);
  // while one is being dragged, this is the order on screen
  const [drag, setDrag] = useState<{ id: string; ids: string[] } | null>(null);
  const ref = useRef(drag);
  ref.current = drag;
  const ids = shown.map((x) => x.id);
  /** the visible ones in a new order, each hidden one left where it was */
  const whole = (next: string[]) => {
    let i = 0;
    return all.map((x) => (ids.includes(x.id) ? next[i++] : x.id));
  };
  const over = (x: number, y: number) => {
    const el = document.elementFromPoint(x, y)?.closest("[data-li]");
    const to = el && box.current?.contains(el) ? el.getAttribute("data-li") : null;
    setDrag((d) => (d && to && to !== d.id ? { ...d, ids: moved(d.ids, d.id, to) } : d));
  };
  const drop = () => {
    const d = ref.current;
    setDrag(null);
    if (d && d.ids.join() !== ids.join()) save(whole(d.ids), "custom");
  };
  // (on the window: the row moves in the page while it's dragged)
  const live = useRef({ over, drop });
  live.current = { over, drop };
  const dragging = !!drag;
  useEffect(() => {
    if (!dragging) return;
    const move = (e: PointerEvent) => live.current.over(e.clientX, e.clientY);
    const up = () => live.current.drop();
    const cancel = () => setDrag(null);
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
    };
  }, [dragging]);
  const list = drag ? (drag.ids.map((id) => shown.find((x) => x.id === id)).filter(Boolean) as T[]) : shown;
  return (
    <div ref={box}>
      <div className="li-head">
        <span className="grow">{title}</span>
        <select aria-label={`Sort ${title.replace("📌 ", "")}`} value={sort} onChange={(e) => save(all.map((x) => x.id), e.target.value as Sort)}>
          {SORTS.map(([v, label]) => (
            <option key={v} value={v}>
              {label}
            </option>
          ))}
        </select>
      </div>
      {list.map((x, i) => {
        const by = (n: number) => save(whole(moved(ids, x.id, ids[i + n])), "custom");
        return (
          <div key={x.id} data-li={x.id}>
            {row(x, {
              dragging: drag?.id === x.id,
              handle: still ? null : (
                <button
                  type="button"
                  className="li-grip"
                  aria-label={`Move ${x.name}`}
                  title="Drag to move"
                  onClick={(e) => e.stopPropagation()}
                  onPointerDown={(e) => {
                    e.stopPropagation();
                    if (e.button === 0) (e.preventDefault(), setDrag({ id: x.id, ids }));
                  }}
                  onContextMenu={(e) => (e.preventDefault(), e.stopPropagation())}
                >
                  ≡
                </button>
              ),
              menu: (e, first, rest) => {
                e.preventDefault();
                e.stopPropagation();
                openMenu(e, [...first, ...(!still && i > 0 ? [{ label: "Move up", onClick: () => by(-1) }] : []), ...(!still && i < list.length - 1 ? [{ label: "Move down", onClick: () => by(1) }] : []), ...rest]);
              },
            })}
          </div>
        );
      })}
    </div>
  );
}

export const MoreButton = ({ name, onClick }: { name: string; onClick: (e: React.MouseEvent) => void }) => (
  <button type="button" className="li-more" aria-label={`More for ${name}`} title="More" onClick={onClick}>
    <Icon name="more" size={18} />
  </button>
);

export const ListSearch = ({ value, onChange, label }: { value: string; onChange: (v: string) => void; label: string }) => (
  <input type="search" className="li-search" aria-label={label} placeholder={label} value={value} onChange={(e) => onChange(e.target.value)} />
);
