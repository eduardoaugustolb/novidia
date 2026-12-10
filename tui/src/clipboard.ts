import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { getNativeClipboard } from "./pi-tui/native-platform";

export const MAX_CLIPBOARD_IMAGE_BYTES = 1024 * 1024;
const run = promisify(execFile);

export async function readClipboard(format: "image/png" | "text/plain"): Promise<Uint8Array | string | null> {
  if (process.platform === "linux") {
    const readers = [
      ...(process.env.WAYLAND_DISPLAY ? [["wl-paste", "--no-newline", "--type", format]] : []),
      ...(process.env.DISPLAY ? [["xclip", "-selection", "clipboard", "-t", format === "text/plain" ? "UTF8_STRING" : format, "-o"]] : []),
    ];
    for (const [command, ...args] of readers) {
      try {
        const { stdout } = await run(command!, args, {
          encoding: "buffer",
          maxBuffer: MAX_CLIPBOARD_IMAGE_BYTES + 1,
          timeout: 1500,
        });
        return format === "image/png" ? stdout : stdout.toString("utf8");
      } catch (error) {
        if ((error as { code?: string }).code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER") {
          throw new Error("Clipboard content exceeds 1 MiB.");
        }
      }
    }
  }
  const clipboard = getNativeClipboard();
  return (await (format === "image/png" ? clipboard?.getImage() : clipboard?.getText())) ?? null;
}
