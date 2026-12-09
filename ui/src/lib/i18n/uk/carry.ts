// «Продовжити на телефоні»: кнопка, причини недоступності, тости та підказка.
import type { carryEn } from "../en/carry";

export const carryUk: typeof carryEn = {
  continueOn: (name) => `Продовжити на ${name}`,
  continuePhone: "Продовжити на телефоні",
  unreachable: "Телефон не на зв'язку: відкрийте Mixtape на телефоні",
  outdated: "Оновіть Mixtape на телефоні",
  emptyQueue: "Черга порожня",
  sending: "Надсилаю на телефон…",
  playingOn: (name) => `Грає на ${name}`,
  refused: {
    nothing: "Телефон не може зіграти нічого з цієї черги",
    busy: "Телефон зайнятий, повторіть за мить",
    invalid: "Телефон не зміг прочитати цю чергу",
    timeout: "Телефон не відповів",
    unreachable: "Телефон не на зв'язку: відкрийте Mixtape на телефоні",
    failed: "Не вдалося продовжити на телефоні",
  },
  hint: (name) => `Грало на ${name} — продовжити?`,
  hintAction: "Продовжити",
  hintDismiss: "Сховати",
  hotkey: "Продовжити на телефоні",
};
export const carry = { carry: carryUk };
