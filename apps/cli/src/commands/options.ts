import { Flag } from "effect/cli";
import { Option, Schema } from "effect";

/** JSON for scripts, text for a dialog or a log, Markdown for a build summary or a review. */
export const ChangeOutputFormat = Schema.Literals(["json", "text", "markdown"]);

export function optionalFlag(name: string) {
	return Flag.String(name).pipe(Flag.optional);
}

export function optionalValue<A>(value: Option.Option<A>): A | undefined {
	return Option.isSome(value) ? value.value : undefined;
}

export function readerFields(reader: Option.Option<string>) {
	const value = optionalValue(reader);
	return value === undefined ? {} : { reader: value };
}

export function positiveIntegerFlag(name: string, message: string) {
	return Flag.Int(name).pipe(
		Flag.filter(
			(value) => value > 0,
			() => message
		)
	);
}

export function nonNegativeIntegerFlag(name: string, message: string) {
	return Flag.Int(name).pipe(
		Flag.filter(
			(value) => value >= 0,
			() => message
		)
	);
}
