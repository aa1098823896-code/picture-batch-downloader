import init, {configure_locales} from "./runtime/bindings.js";
import messageKeys from "./locale-keys.js";

export * from "./runtime/bindings.js";
export const ready = init().then(() => configure_locales(messageKeys));
