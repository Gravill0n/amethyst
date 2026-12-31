import { m } from "./paraglide/messages.js";
import { getLocale, locales, setLocale } from "./paraglide/runtime.js";

// setLocale persists to localStorage and reloads the page (Paraglide's default).
export function LanguageSwitch() {
	const current = getLocale();
	return (
		<fieldset
			aria-label={m.language_label()}
			className="flex gap-1 border-0 p-0"
		>
			{locales.map((locale) => (
				<button
					key={locale}
					type="button"
					aria-pressed={locale === current}
					onClick={() => setLocale(locale)}
					className="rounded px-2 py-1 text-sm font-medium aria-pressed:bg-raised aria-pressed:ring-1 aria-pressed:ring-accent"
				>
					{locale.toUpperCase()}
				</button>
			))}
		</fieldset>
	);
}
