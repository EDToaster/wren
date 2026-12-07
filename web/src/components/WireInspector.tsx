import { useState } from "react";
import { toHex } from "../protocol";
import { useDevice } from "../state/device";
import { Button, cx } from "./ui";

export function WireInspector() {
  const { traffic, clearTraffic, connection } = useDevice();
  const [open, setOpen] = useState(false);
  const recent = traffic.slice(-60).reverse();
  return (
    <div className={cx("wire", open && "open")}>
      <button type="button" className="wire-toggle" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        <span>Wire inspector</span>
        <span className="muted small">
          {traffic.length} messages · {connection?.packetSize ?? 64} B packets
        </span>
        <span className="wire-chev">{open ? "▾" : "▴"}</span>
      </button>
      {open && (
        <div className="wire-body">
          <div className="wire-actions">
            <span className="muted small">Postcard payloads (before framing). Newest first.</span>
            <Button size="sm" variant="ghost" onClick={clearTraffic}>
              Clear
            </Button>
          </div>
          <table className="table wire-table">
            <thead>
              <tr>
                <th />
                <th>id</th>
                <th>message</th>
                <th>bytes</th>
                <th>pkts</th>
                <th>postcard hex</th>
              </tr>
            </thead>
            <tbody>
              {recent.map((e, i) => (
                <tr key={`${e.at}-${e.msgId}-${e.direction}-${i}`}>
                  <td className={e.direction === "out" ? "dir-out" : "dir-in"}>{e.direction === "out" ? "→" : "←"}</td>
                  <td>{e.msgId}</td>
                  <td>{e.summary}</td>
                  <td>{e.payload.length}</td>
                  <td>{e.packets}</td>
                  <td className="hex">{toHex(e.payload)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
