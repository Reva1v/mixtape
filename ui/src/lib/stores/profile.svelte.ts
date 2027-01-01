// Who this person is on this device (specs/025 in mixtape): the nickname and the picture they chose, else the
// account's. Kept on this device only.
import type { OwnProfile } from "$lib/ipc/bindings/OwnProfile";
import { coverUrl, invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import { downloads } from "./downloads.svelte";
import { toasts } from "./overlay.svelte";

export interface ProfileDeps {
  get: () => Promise<OwnProfile>;
  set: (profile: OwnProfile) => Promise<OwnProfile>;
  accountName: () => string | undefined;
  /** The address of the account's picture. */
  accountPicture: () => string | undefined;
  notify: (text: string) => void;
}


export class ProfileStore {
  own = $state.raw<OwnProfile>({});
  #deps: ProfileDeps;
  /** What the core has for sure. */
  #kept: OwnProfile = {};
  #turn = 0;
  #last: Promise<void> = Promise.resolve();

  constructor(deps: ProfileDeps) {
    this.#deps = deps;
  }

  get name(): string {
    return this.own.name?.trim() || this.accountName;
  }
  get accountName(): string {
    return this.#deps.accountName()?.trim() ?? "";
  }
  get picture(): string | undefined {
    return this.own.picture || this.#deps.accountPicture();
  }
  /** Something here is the person's own, not the account's. */
  get changed(): boolean {
    return !!(this.own.name?.trim() || this.own.picture);
  }

  async load() {
    const turn = this.#turn;
    try {
      const kept = await this.#deps.get();
      // Changed meanwhile: that is newer.
      if (turn === this.#turn) this.own = this.#kept = kept;
    } catch (e) {
      // An older core has no profile: the account's is shown.
      console.warn("profile_get unavailable", e);
    }
  }

  setName(name: string) {
    return this.#save({ ...this.own, name: name.trim() ? name : undefined });
  }
  setPicture(picture: string) {
    return this.#save({ ...this.own, picture });
  }
  /** Back to the account's name and picture. */
  reset() {
    return this.#save({});
  }

  /** Shown at once; saved one after another, so that the last one stays. */
  #save(next: OwnProfile): Promise<void> {
    const turn = ++this.#turn;
    this.own = next;
    this.#last = this.#last.then(async () => {
      // Typed over already: only the newest is worth saving.
      if (turn !== this.#turn) return;
      try {
        this.#kept = await this.#deps.set(next);
      } catch (e) {
        if (turn !== this.#turn) return;
        this.own = this.#kept;
        this.#deps.notify(e instanceof Error && e.message ? e.message : t.settings.failed);
      }
    });
    return this.#last;
  }
}

export const profile = new ProfileStore({
  get: () => invoke<OwnProfile>("profile_get"),
  set: (profile) => invoke<OwnProfile>("profile_set", { profile }),
  accountName: () => (downloads.account.connected ? downloads.account.name : undefined),
  accountPicture: () => (downloads.account.connected ? (coverUrl(downloads.account.avatar, 300) ?? undefined) : undefined),
  notify: (text) => toasts.push(text, "error"),
});
