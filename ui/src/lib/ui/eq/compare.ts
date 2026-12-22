// «Compare» is held, not switched: with the pointer, Space or Enter, and let go by every way
// a hold can end. A click that had no hold (a screen reader's) switches it.

export interface CompareHost {
  set: (on: boolean) => void;
  get: () => boolean;
}

interface PointerLike {
  button: number;
  pointerId: number;
  currentTarget: unknown;
}
interface KeyLike {
  key: string;
  repeat: boolean;
  preventDefault: () => void;
  stopPropagation: () => void;
}

const holds = (key: string) => key === " " || key === "Enter";

export function createCompare({ set, get }: CompareHost) {
  const release = () => set(false);
  return {
    pointerDown(e: PointerLike) {
      if (e.button !== 0) return;
      // The release must be heard even when the pointer has slid off the button.
      (e.currentTarget as { setPointerCapture?: (id: number) => void })?.setPointerCapture?.(e.pointerId);
      set(true);
    },
    pointerUp: release,
    pointerCancel: release,
    lostCapture: release,
    blur: release,
    keyDown(e: KeyLike) {
      if (!holds(e.key)) return;
      // Neither the player nor the button's own click may hear it.
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) set(true);
    },
    keyUp(e: KeyLike) {
      if (!holds(e.key)) return;
      e.preventDefault();
      e.stopPropagation();
      set(false);
    },
    /** `detail` is 0 for a click nobody pressed a mouse button for. */
    click(e: { detail: number }) {
      if (e.detail === 0) set(!get());
    },
  };
}
