# Feature Specification: The order of the player bar's buttons

**Branch**: `020-hidden-addresses` (shipped together) | **Created**: 2026-12-30

**Input** (owner, 2026-12-30): in «Быстрые действия» buttons can be shown and hidden but not moved; the user wants to
put any of them first, second, third. And when a button leaves the bar there is a small jerk at the very end.

## User stories

### US1 - Any order (P1)

1. A row of the list is dragged by its grip; the bar follows, and the order survives a restart.
2. The same with the keyboard: arrows on the grip.
3. The volume can be moved but not hidden.
4. «Сбросить» brings back the usual set and order.

### US2 - A button leaves smoothly (P1)

1. When a button is hidden, the others close the gap with no jump at the end; the same when it appears.

### US3 - The same bar in Droplet Island (P1; owner, 2026-12-30)

1. In the island's frame the bar has the listener's own buttons in his order, «⋯» and «Настроить панель…», as in
   Mixtape's window. Only «Мини-плеер» is missing: it is a window of its own.
2. The full-screen player has no phone button, and in its cover menu «Таймер сна» stands right before «О треке».

### US4 - Dragged right in the bar (P1; owner, 2026-12-30)

1. A button of the bar, the volume included, is pressed and dragged left or right; the neighbours step aside and it
   stays where it is let go. It works at any time, with «Быстрые действия» open too (which then stays open).
2. A press without a drag stays the button's click; the release that ends a drag presses nothing.
3. Escape, a lost window or a cancelled pointer puts the button back.
4. Nothing jumps, neither during the drag nor when it lands.

### Edge cases

- A saved order with unknown, repeated or missing names: known ones keep their place, missing ones take their usual one.
- Reduced motion: no animation, the same result.

## Success criteria

- **SC-001** Any button can be put in any place in one drag.
- **SC-002** In frames of the removal the neighbours' positions change monotonically and the last step is not larger
  than the ones before it.
