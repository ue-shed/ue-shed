/** Preserve both first-seen key order and the order of evidence inside each group. */
export function groupBy<A>(items: readonly A[], keyOf: (item: A) => string): Map<string, A[]> {
	const groups = new Map<string, A[]>();
	for (const item of items) {
		const key = keyOf(item);
		const group = groups.get(key);
		if (group) group.push(item);
		else groups.set(key, [item]);
	}
	return groups;
}
