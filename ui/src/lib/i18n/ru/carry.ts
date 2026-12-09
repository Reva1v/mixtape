// «Продолжить на телефоне»: кнопка, причины недоступности, тосты и подсказка.
import type { carryEn } from "../en/carry";

export const carryRu: typeof carryEn = {
  continueOn: (name) => `Продолжить на ${name}`,
  continuePhone: "Продолжить на телефоне",
  unreachable: "Телефон не на связи: откройте Mixtape на телефоне",
  outdated: "Обновите Mixtape на телефоне",
  emptyQueue: "Очередь пуста",
  sending: "Отправляю на телефон…",
  playingOn: (name) => `Играет на ${name}`,
  refused: {
    nothing: "Телефон не может сыграть ничего из этой очереди",
    busy: "Телефон занят, повторите через мгновение",
    invalid: "Телефон не смог прочитать эту очередь",
    timeout: "Телефон не ответил",
    unreachable: "Телефон не на связи: откройте Mixtape на телефоне",
    failed: "Не удалось продолжить на телефоне",
  },
  hint: (name) => `Играло на ${name} — продолжить?`,
  hintAction: "Продолжить",
  hintDismiss: "Скрыть",
  hotkey: "Продолжить на телефоне",
};
export const carry = { carry: carryRu };
