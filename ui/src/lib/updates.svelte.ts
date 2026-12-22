// The newer version, if any: one state for the whole application.
import { api, onUpdateProgress, type Update } from "./api";

class Updates {
  found = $state.raw<Update | null>(null);
  step = $state<"idle" | "checking" | "none" | "found" | "loading" | "ready">("idle");
  progress = $state(0);
  error = $state<string | null>(null);
  /** Put aside until the next start. */
  later = $state(false);
  /** Hands the file to the system; a computer first closes what is open. */
  finish: () => Promise<void> = api.installUpdate;

  /** `asked`: by the user, who then wants an answer whatever it is. */
  async check(asked: boolean) {
    if (this.step === "checking" || this.step === "loading") return;
    const before = this.step;
    this.step = "checking";
    this.error = null;
    try {
      this.found = await api.checkUpdate();
      this.step = this.found ? "found" : asked ? "none" : "idle";
      if (asked) this.later = false;
    } catch (e) {
      this.step = before === "none" ? "idle" : before;
      if (asked) this.error = String(e);
    }
  }

  async install() {
    if (this.step === "loading") return;
    this.error = null;
    try {
      if (this.step !== "ready") {
        this.progress = 0;
        this.step = "loading";
        const stop = await onUpdateProgress((p) => (this.progress = p));
        try {
          await api.downloadUpdate();
        } finally {
          stop();
        }
        this.step = "ready";
      }
      await this.finish();
    } catch (e) {
      if (this.step === "loading") this.step = "found";
      this.error = String(e);
    }
  }
}

export const updates = new Updates();
