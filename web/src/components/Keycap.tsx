import { actionLabel, type Action } from "../protocol";
import type { KeyRender } from "./Keyboard";

/** Standard keycap rendering for an `Action`. */
export function renderActionKey(action: Action | undefined, layerNames: string[], profileNames: string[], extraClass?: string): KeyRender {
  if (!action) return { content: null, className: "tone-none" };
  const l = actionLabel(action, layerNames, profileNames);
  return {
    className: `tone-${l.tone}${extraClass ? ` ${extraClass}` : ""}`,
    title: l.title,
    content: (
      <>
        <span className={`key-tap${l.tap.length > 4 ? " key-tap-long" : l.tap.length > 3 ? " key-tap-text" : ""}`}>{l.tap}</span>
        {l.hold && <span className="key-hold">{l.hold}</span>}
      </>
    ),
  };
}
