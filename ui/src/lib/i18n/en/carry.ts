// «Continue on phone»: the button, its disabled reasons, the toasts and the hint (lib/ui/ContinueButton).
export const carryEn = {
  continueOn: (name: string) => `Continue on ${name}`,
  continuePhone: "Continue on phone",
  unreachable: "Phone isn't reachable: open Mixtape on your phone",
  outdated: "Update Mixtape on your phone",
  emptyQueue: "The queue is empty",
  sending: "Sending to the phone…",
  playingOn: (name: string) => `Playing on ${name}`,
  refused: {
    nothing: "The phone can't play anything from this queue",
    busy: "The phone is busy, try again in a moment",
    invalid: "The phone couldn't read this queue",
    timeout: "The phone didn't answer",
    unreachable: "Phone isn't reachable: open Mixtape on your phone",
    failed: "Couldn't continue on the phone",
  },
  hint: (name: string) => `Played on ${name}: continue?`,
  hintAction: "Continue",
  hintDismiss: "Dismiss",
  hotkey: "Continue on phone",
};
export const carry = { carry: carryEn };
