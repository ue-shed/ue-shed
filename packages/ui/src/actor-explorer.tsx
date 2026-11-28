import * as stylex from "@stylexjs/stylex";
import { ActorExplorerUtilities } from "./actor-explorer-toolbar.js";
import { createVirtualizer } from "./virtualizer.js";
import { tokens } from "@ue-shed/ui-theme/tokens.stylex.js";
import {
	For,
	Show,
	createEffect,
	createMemo,
	createSignal,
	createUniqueId,
	onCleanup,
	untrack
} from "solid-js";

import type { JSX } from "@solidjs/web";
import { pointMapColorForClass } from "./point-map-core.js";
import {
	actorExplorerMatches,
	type ActorExplorerClassOption,
	type ActorExplorerFilters,
	type ActorExplorerItem
} from "./actor-explorer-core.js";

export {
	actorExplorerMatches,
	actorExplorerMatchesQuery,
	noActorExplorerFilters
} from "./actor-explorer-core.js";
export type {
	ActorExplorerClassOption,
	ActorExplorerFilters,
	ActorExplorerItem
} from "./actor-explorer-core.js";

function classLabel(option: ActorExplorerClassOption): string {
	return option.label ?? option.classPath.split(".").at(-1) ?? option.classPath;
}

function itemSecondary(item: ActorExplorerItem): string | undefined {
	return item.secondary === undefined || item.secondary === item.label
		? undefined
		: item.secondary;
}

/**
 * A shared actor browser for saved maps, live worlds, and historical sessions. Data adapters own
 * identity and domain semantics; this component owns the common search, class facets, list
 * selection, and scroll-to-selection behavior.
 */
export function ActorExplorer(props: {
	readonly ariaLabel?: string;
	/** Enables browser clipboard and device-local presets; requires EffectRuntimeProvider. */
	readonly utilities?: boolean;
	/** Current selected metadata, without rebuilding the complete actor catalog. */
	readonly selectedDetails?: Pick<ActorExplorerItem, "location" | "actorGuid">;
	readonly classMode?: "filter" | "target";
	readonly classSelection?: "multiple" | "single";
	readonly classOptions?: ReadonlyArray<ActorExplorerClassOption>;
	readonly density?: "comfortable" | "compact";
	readonly disabled?: boolean;
	readonly emptyLabel?: string;
	readonly extraControls?: JSX.Element;
	readonly filters: ActorExplorerFilters;
	readonly itemListLabel?: string;
	readonly items: ReadonlyArray<ActorExplorerItem>;
	readonly label?: string;
	readonly onClassPathsChange?: (classPaths: readonly string[] | undefined) => void;
	readonly onClassTargetChange?: (classPath: string | undefined) => void;
	readonly onFocus?: (key: string) => void;
	readonly onFiltersChange: (filters: ActorExplorerFilters) => void;
	readonly onSelect: (key: string | undefined) => void;
	readonly queryAriaLabel?: string;
	readonly role?: "complementary" | "region";
	readonly selectedClassPath: string | undefined;
	readonly selectedKey: string | undefined;
	readonly title?: string;
}) {
	const rowRefs = new Map<string, HTMLButtonElement>();
	const [keyboardFocus, setKeyboardFocus] = createSignal<string>();
	let listRef: HTMLDivElement | undefined;
	const classFiltersId = createUniqueId();
	const [classMenuOpen, setClassMenuOpen] = createSignal(false);
	const [collapsedClasses, setCollapsedClasses] = createSignal<ReadonlySet<string>>(new Set());
	const classOptions = createMemo(() => {
		if (props.classOptions !== undefined) return props.classOptions;
		const counts = new Map<string, number>();
		for (const item of props.items)
			counts.set(item.classPath, (counts.get(item.classPath) ?? 0) + 1);
		return [...counts].map(([classPath, count]) => ({ classPath, count }));
	});
	const filteredClassOptions = createMemo(() => {
		const query = props.filters.query.trim().toLocaleLowerCase();
		if (query.length === 0) return classOptions();
		return classOptions().filter(
			(option) =>
				option.classPath.toLocaleLowerCase().includes(query) ||
				classLabel(option).toLocaleLowerCase().includes(query)
		);
	});
	const visibleItems = createMemo(() => {
		const filters =
			props.classMode === "target" && props.selectedClassPath !== undefined
				? { ...props.filters, classPaths: [props.selectedClassPath] }
				: props.filters;
		return props.items.filter((item) => actorExplorerMatches(item, filters));
	});
	const actorGroups = createMemo(() => {
		const optionLabels = new Map(
			classOptions().map((option) => [option.classPath, classLabel(option)] as const)
		);
		const groups = new Map<
			string,
			{
				readonly classPath: string;
				readonly label: string;
				readonly items: ActorExplorerItem[];
			}
		>();
		for (const item of visibleItems()) {
			const group = groups.get(item.classPath);
			if (group === undefined) {
				groups.set(item.classPath, {
					classPath: item.classPath,
					items: [item],
					label: optionLabels.get(item.classPath) ?? classLabel({ ...item, count: 0 })
				});
			} else {
				group.items.push(item);
			}
		}
		return [...groups.values()].sort((left, right) => left.label.localeCompare(right.label));
	});
	const activeClassCount = createMemo(() => {
		if (props.classMode === "target") return props.selectedClassPath === undefined ? 0 : 1;
		return props.filters.classPaths?.length ?? classOptions().length;
	});
	type Row =
		| {
				readonly kind: "group";
				readonly key: string;
				readonly group: ReturnType<typeof actorGroups>[number];
		  }
		| { readonly kind: "actor"; readonly key: string; readonly item: ActorExplorerItem };
	const rows = createMemo(() =>
		actorGroups().flatMap((group): Row[] => [
			{ kind: "group", key: `group:${group.classPath}`, group },
			...(collapsedClasses().has(group.classPath)
				? []
				: group.items.map((item): Row => ({
						kind: "actor",
						key: `actor:${item.key}`,
						item
					})))
		])
	);
	const virtualizer = createVirtualizer<HTMLDivElement, HTMLLIElement>({
		get count() {
			return rows().length;
		},
		getScrollElement: () => listRef ?? null,
		getItemKey: (index) => rows()[index]?.key ?? index,
		estimateSize: (index) =>
			rows()[index]?.kind === "group" ? 28 : props.density === "compact" ? 34 : 42,
		overscan: 6
	});
	const focusRequestedActor = (key: string) => {
		requestAnimationFrame(() => {
			const row = rowRefs.get(key);
			if (row?.isConnected && keyboardFocus() === key) {
				row.focus({ preventScroll: true });
				if (document.activeElement === row) setKeyboardFocus(undefined);
			}
		});
	};
	createEffect(keyboardFocus, (key) => {
		if (key !== undefined) focusRequestedActor(key);
	});

	const actorRows = createMemo(() => rows().filter((row) => row.kind === "actor"));
	const moveActorFocus = (event: KeyboardEvent, key: string) => {
		if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
		const actors = actorRows();
		const current = actors.findIndex((row) => row.item.key === key);
		let target = current;
		switch (event.key) {
			case "ArrowDown":
				target = Math.min(actors.length - 1, current + 1);
				break;
			case "ArrowUp":
				target = Math.max(0, current - 1);
				break;
			case "Home":
				target = 0;
				break;
			case "End":
				target = actors.length - 1;
				break;
		}
		const next = actors[target];
		if (!next) return;
		event.preventDefault();
		event.stopPropagation();
		setKeyboardFocus(next.item.key);
		if (next.item.key !== props.selectedKey) props.onSelect(next.item.key);
		const index = rows().findIndex((row) => row.key === next.key);
		virtualizer.scrollToIndex(index, { align: "auto" });
	};

	const classSummary = createMemo(() => {
		const count = activeClassCount();
		if (props.classMode === "target") return count === 0 ? "CHOOSE CLASS" : "CLASS TARGET";
		return count === classOptions().length
			? "ALL CLASSES"
			: `${count} CLASS${count === 1 ? "" : "ES"}`;
	});

	createEffect(
		() => ({ key: props.selectedKey, currentRows: rows() }),
		({ key, currentRows }) => {
			if (key === undefined) return;
			const index = currentRows.findIndex(
				(row) => row.kind === "actor" && row.item.key === key
			);
			if (index >= 0) untrack(() => virtualizer.scrollToIndex(index, { align: "auto" }));
		}
	);
	createEffect(
		() => props.items.find((item) => item.key === props.selectedKey),
		(selected) => {
			if (selected === undefined) return;
			setCollapsedClasses((current) => {
				if (!current.has(selected.classPath)) return current;
				const next = new Set(current);
				next.delete(selected.classPath);
				return next;
			});
		}
	);

	const setQuery = (query: string) => props.onFiltersChange({ ...props.filters, query });
	const toggleClass = (classPath: string) => {
		if (props.classMode === "target") {
			props.onClassTargetChange?.(
				props.selectedClassPath === classPath ? undefined : classPath
			);
			return;
		}
		const current = new Set(
			props.filters.classPaths ?? classOptions().map((option) => option.classPath)
		);
		if (props.classSelection === "single") {
			if (props.filters.classPaths !== undefined && current.has(classPath)) current.clear();
			else {
				current.clear();
				current.add(classPath);
			}
		} else if (current.has(classPath)) current.delete(classPath);
		else current.add(classPath);
		const next = [...current];
		props.onClassPathsChange?.(next.length === classOptions().length ? undefined : next);
	};
	const invertClasses = () => {
		if (props.classMode === "target") return;
		const current = new Set(
			props.filters.classPaths ?? classOptions().map((option) => option.classPath)
		);
		const next = classOptions()
			.filter((option) => !current.has(option.classPath))
			.map((option) => option.classPath);
		props.onClassPathsChange?.(next.length === classOptions().length ? undefined : next);
	};
	const toggleClassGroup = (classPath: string) => {
		setCollapsedClasses((current) => {
			const next = new Set(current);
			if (next.has(classPath)) next.delete(classPath);
			else next.add(classPath);
			return next;
		});
	};

	return (
		<section
			aria-label={props.ariaLabel ?? "Actor explorer"}
			role={props.role}
			onKeyDown={(event) => {
				if (event.key === "Escape") setClassMenuOpen(false);
			}}
			{...stylex.attrs(
				styles.explorer,
				props.density === "compact" && !props.utilities && styles.explorerCompact
			)}
		>
			<div
				{...stylex.attrs(
					styles.header,
					props.density === "compact" && styles.headerCompact
				)}
			>
				<div>
					<span {...stylex.attrs(styles.kicker)}>{props.label ?? "ACTOR EXPLORER"}</span>
					<Show when={props.title}>
						{(title) => <strong {...stylex.attrs(styles.title)}>{title()}</strong>}
					</Show>
				</div>
				<span {...stylex.attrs(styles.count)}>
					{visibleItems().length} / {props.items.length}
				</span>
			</div>
			<label
				{...stylex.attrs(
					styles.search,
					props.density === "compact" && styles.searchCompact
				)}
			>
				<span>FIND ACTOR OR CLASS</span>
				<input
					aria-label={props.queryAriaLabel ?? "Find actor or class"}
					disabled={props.disabled}
					value={props.filters.query}
					onInput={(event) => setQuery(event.currentTarget.value)}
					placeholder="label: class: path: package: guid:"
					{...stylex.attrs(styles.searchInput)}
				/>
			</label>
			<Show when={props.utilities}>
				<ActorExplorerUtilities
					filters={props.filters}
					onFiltersChange={(filters) => {
						props.onFiltersChange(filters);
						props.onClassPathsChange?.(filters.classPaths);
					}}
					selected={(() => {
						const item = props.items.find((item) => item.key === props.selectedKey);
						return item ? { ...item, ...props.selectedDetails } : undefined;
					})()}
					disabled={props.disabled ?? false}
					presetsEnabled={props.classMode !== "target"}
					singleClass={props.classSelection === "single"}
				/>
			</Show>
			<Show when={classOptions().length > 0}>
				<div {...stylex.attrs(styles.classMenu)}>
					<div
						{...stylex.attrs(
							styles.classToolbar,
							props.density === "compact" && styles.classToolbarCompact
						)}
					>
						<span {...stylex.attrs(styles.classToolbarLabel)}>CLASS FILTER</span>
						<button
							type="button"
							disabled={props.disabled}
							aria-expanded={classMenuOpen() ? "true" : "false"}
							aria-controls={classFiltersId}
							aria-label="Toggle actor class filters"
							onClick={() => setClassMenuOpen((open) => !open)}
							{...stylex.attrs(styles.classSummary)}
						>
							{classSummary()}{" "}
							<b>
								{activeClassCount()}/{classOptions().length}
							</b>{" "}
							<span>{classMenuOpen() ? "⌃" : "⌄"}</span>
						</button>
					</div>
					<Show when={classMenuOpen()}>
						<div
							id={classFiltersId}
							aria-label="Actor class filters"
							{...stylex.attrs(
								styles.classFilters,
								props.density === "compact" && styles.classFiltersCompact
							)}
						>
							<div {...stylex.attrs(styles.classFiltersHeader)}>
								<div>
									<strong>FILTER CLASSES</strong>
									<span>
										{filteredClassOptions().length} of {classOptions().length}{" "}
										shown
									</span>
								</div>
								<div {...stylex.attrs(styles.classFilterActions)}>
									<Show
										when={
											props.classMode !== "target" &&
											props.classSelection !== "single"
										}
									>
										<button
											type="button"
											disabled={props.disabled}
											title="Invert which actor classes are selected"
											onClick={invertClasses}
											{...stylex.attrs(styles.classAction)}
										>
											INVERT
										</button>
									</Show>
									<button
										type="button"
										onClick={() => setClassMenuOpen(false)}
										{...stylex.attrs(styles.classAction)}
									>
										CLOSE
									</button>
								</div>
							</div>
							<div {...stylex.attrs(styles.classOptionGrid)}>
								<For each={filteredClassOptions()}>
									{(option) => {
										const active = () =>
											props.classMode === "target"
												? props.selectedClassPath === option.classPath
												: props.filters.classPaths === undefined ||
													props.filters.classPaths.includes(
														option.classPath
													);
										return (
											<button
												type="button"
												disabled={props.disabled}
												aria-pressed={active() ? "true" : "false"}
												onClick={() => toggleClass(option.classPath)}
												{...stylex.attrs(
													styles.classOption,
													active() && styles.classOptionActive
												)}
											>
												<i
													{...stylex.attrs(styles.swatch)}
													style={{
														"background-color": pointMapColorForClass(
															option.classPath
														)
													}}
												/>
												<span {...stylex.attrs(styles.classOptionLabel)}>
													{classLabel(option)}
												</span>
												<b>{option.count}</b>
											</button>
										);
									}}
								</For>
							</div>
						</div>
					</Show>
				</div>
			</Show>
			<Show when={props.extraControls}>{props.extraControls}</Show>
			<div
				ref={(element) => {
					listRef = element;
				}}
				{...stylex.attrs(styles.list)}
			>
				<ul
					aria-label={props.itemListLabel ?? "Actors"}
					{...stylex.attrs(styles.virtualList)}
					style={{ height: virtualizer.getTotalSize() + "px" }}
				>
					<For each={virtualizer.getVirtualItems()} keyed={(row) => row.key}>
						{(virtualRow) => (
							<li
								data-index={virtualRow().index}
								aria-posinset={virtualRow().index + 1}
								aria-setsize={rows().length}
								ref={(element) => virtualizer.measureElement(element)}
								{...stylex.attrs(styles.virtualRow)}
								style={{ transform: "translateY(" + virtualRow().start + "px)" }}
							>
								<Show keyed when={rows()[virtualRow().index]}>
									{(row) =>
										row.kind === "group"
											? (() => {
													const group = row.group;
													return (
														<button
															type="button"
															aria-expanded={
																!collapsedClasses().has(
																	group.classPath
																)
																	? "true"
																	: "false"
															}
															onClick={() =>
																toggleClassGroup(group.classPath)
															}
															{...stylex.attrs(
																styles.classGroupHeader,
																props.density === "compact" &&
																	styles.classGroupHeaderCompact
															)}
														>
															<span
																{...stylex.attrs(
																	styles.classGroupDisclosure
																)}
															>
																{collapsedClasses().has(
																	group.classPath
																)
																	? "▸"
																	: "▾"}
															</span>
															<strong
																{...stylex.attrs(
																	styles.classGroupLabel
																)}
															>
																{group.label}
															</strong>
															<small>{group.items.length}</small>
														</button>
													);
												})()
											: (() => {
													const item = row.item;
													onCleanup(() => rowRefs.delete(item.key));
													return (
														<button
															ref={(element) => {
																rowRefs.set(item.key, element);
																if (keyboardFocus() === item.key)
																	focusRequestedActor(item.key);
															}}
															type="button"
															onKeyDown={(event) =>
																moveActorFocus(event, item.key)
															}
															disabled={props.disabled}
															aria-pressed={
																props.selectedKey === item.key
																	? "true"
																	: "false"
															}
															title={item.path ?? item.label}
															onClick={() => {
																props.onSelect(item.key);
																props.onFocus?.(item.key);
															}}
															{...stylex.attrs(
																styles.row,
																props.density === "compact" &&
																	styles.rowCompact,
																props.selectedKey === item.key &&
																	styles.rowSelected
															)}
														>
															<span
																{...stylex.attrs(styles.rowGlyph)}
															>
																•
															</span>
															<span {...stylex.attrs(styles.rowCopy)}>
																<strong
																	{...stylex.attrs(
																		styles.rowLabel
																	)}
																>
																	{item.label}
																</strong>
																<Show when={itemSecondary(item)}>
																	{(secondary) => (
																		<small
																			{...stylex.attrs(
																				styles.rowSecondary
																			)}
																		>
																			{secondary()}
																		</small>
																	)}
																</Show>
															</span>
															<Show
																when={
																	item.badges &&
																	item.badges.length > 0
																}
															>
																<div
																	{...stylex.attrs(styles.badges)}
																>
																	<For each={item.badges}>
																		{(badge) => (
																			<em>{badge}</em>
																		)}
																	</For>
																</div>
															</Show>
														</button>
													);
												})()
									}
								</Show>
							</li>
						)}
					</For>
				</ul>
			</div>
			<Show when={visibleItems().length === 0}>
				<p {...stylex.attrs(styles.empty)}>
					{props.emptyLabel ?? "No actors match the current filters."}
				</p>
			</Show>
		</section>
	);
}

const styles = stylex.create({
	explorer: {
		position: "relative",
		display: "flex",
		flexDirection: "column",
		minWidth: 0,
		minHeight: 0,
		maxHeight: "min(70vh, 520px)",
		overflow: "visible",
		borderColor: tokens.colorBorder,
		borderStyle: "solid",
		borderWidth: 1,
		borderRadius: tokens.radiusControl,
		backgroundColor: tokens.colorSurface,
		color: tokens.colorText
	},
	explorerCompact: { maxHeight: 330 },
	header: {
		display: "flex",
		alignItems: "baseline",
		justifyContent: "space-between",
		gap: 8,
		padding: "12px 14px 10px",
		borderBottomColor: tokens.colorBorder,
		borderBottomStyle: "solid",
		borderBottomWidth: 1
	},
	headerCompact: { padding: "9px 11px 7px" },
	kicker: {
		display: "block",
		color: tokens.colorTextMuted,
		fontFamily: tokens.fontMono,
		fontSize: 11,
		fontWeight: 400
	},
	title: {
		display: "block",
		marginTop: 4,
		color: tokens.colorTextStrong,
		fontSize: 14,
		fontWeight: 590,
		letterSpacing: "-0.01em"
	},
	count: { color: tokens.colorTextSubtle, fontFamily: tokens.fontMono, fontSize: 11 },
	search: {
		display: "grid",
		gap: 6,
		padding: "10px 14px 8px",
		color: tokens.colorTextMuted,
		fontSize: 11,
		fontWeight: 500
	},
	searchCompact: { padding: "7px 11px 6px" },
	searchInput: {
		width: "100%",
		boxSizing: "border-box",
		borderColor: { default: tokens.colorBorder, ":focus": tokens.colorTextSubtle },
		borderStyle: "solid",
		borderWidth: 1,
		borderRadius: tokens.radiusControl,
		backgroundColor: tokens.colorSurfaceInset,
		color: tokens.colorTextStrong,
		padding: "7px 9px",
		fontFamily: tokens.fontMono,
		fontSize: 12,
		outlineColor: { default: "transparent", ":focus-visible": tokens.colorTextMuted },
		outlineOffset: 2,
		outlineStyle: "solid",
		outlineWidth: 1
	},
	classMenu: { position: "relative", flex: "0 0 auto", zIndex: 4 },
	classFilters: {
		position: "absolute",
		top: "calc(100% - 1px)",
		left: 12,
		width: "min(460px, calc(100vw - 48px))",
		maxHeight: "min(55vh, 440px)",
		overflow: "hidden",
		borderColor: tokens.colorBorderStrong,
		borderStyle: "solid",
		borderWidth: 1,
		borderRadius: tokens.radiusControl,
		backgroundColor: "#161718f2",
		boxShadow: tokens.shadowOverlay,
		backdropFilter: "blur(8px)"
	},
	classFiltersCompact: { maxHeight: "min(48vh, 360px)", left: 8 },
	classFiltersHeader: {
		display: "flex",
		alignItems: "center",
		justifyContent: "space-between",
		gap: 12,
		padding: "10px 12px",
		borderBottomColor: tokens.colorBorder,
		borderBottomStyle: "solid",
		borderBottomWidth: 1,
		color: tokens.colorTextMuted,
		fontSize: 11,
		fontWeight: 500
	},
	classFilterActions: { display: "flex", gap: 6, flex: "0 0 auto" },
	classOptionGrid: {
		display: "grid",
		gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
		gap: 6,
		maxHeight: "min(46vh, 380px)",
		overflowY: "auto",
		padding: 10
	},
	classToolbar: {
		display: "flex",
		alignItems: "center",
		justifyContent: "space-between",
		gap: 8,
		padding: "7px 14px",
		borderBottomColor: tokens.colorBorder,
		borderBottomStyle: "solid",
		borderBottomWidth: 1,
		color: tokens.colorTextMuted,
		fontSize: 11,
		fontWeight: 500
	},
	classToolbarCompact: { padding: "6px 11px" },
	classToolbarLabel: { whiteSpace: "nowrap" },
	classSummary: {
		minWidth: 0,
		borderColor: tokens.colorBorderStrong,
		borderStyle: "solid",
		borderWidth: 1,
		borderRadius: tokens.radiusBadge,
		backgroundColor: {
			default: "transparent",
			":hover": "rgba(255, 255, 255, 0.04)"
		},
		color: tokens.colorText,
		padding: "4px 8px",
		fontSize: 11,
		fontWeight: 500,
		cursor: "pointer"
	},
	classAction: {
		borderColor: "transparent",
		borderStyle: "solid",
		borderWidth: 1,
		backgroundColor: {
			default: "transparent",
			":hover": "rgba(255, 255, 255, 0.04)"
		},
		color: tokens.colorTextMuted,
		padding: "4px 8px",
		fontSize: 11,
		fontWeight: 500,
		cursor: "pointer"
	},
	classOption: {
		display: "inline-flex",
		alignItems: "center",
		justifyContent: "space-between",
		gap: 5,
		minWidth: 0,
		width: "100%",
		borderColor: tokens.colorBorder,
		borderStyle: "solid",
		borderWidth: 1,
		backgroundColor: { default: "transparent", ":hover": "rgba(255, 255, 255, 0.04)" },
		color: tokens.colorText,
		padding: "5px 8px",
		fontSize: 12,
		cursor: "pointer",
		textAlign: "left"
	},
	classOptionLabel: {
		flex: "1 1 auto",
		minWidth: 0,
		overflow: "hidden",
		textOverflow: "ellipsis",
		whiteSpace: "nowrap"
	},
	virtualList: { position: "relative", listStyle: "none", margin: 0, padding: 0 },
	virtualRow: { position: "absolute", top: 0, left: 0, width: "100%" },
	classGroupHeader: {
		width: "100%",
		display: "grid",
		gridTemplateColumns: "14px minmax(0, 1fr) auto",
		alignItems: "center",
		gap: 5,
		borderStyle: "none",
		borderWidth: 0,
		borderBottomColor: tokens.colorBorder,
		borderBottomStyle: "solid",
		borderBottomWidth: 1,
		backgroundColor: {
			default: "transparent",
			":hover": "rgba(255, 255, 255, 0.03)"
		},
		color: tokens.colorTextMuted,
		padding: "6px 10px",
		textAlign: "left",
		fontSize: 11,
		fontWeight: 500,
		cursor: "pointer"
	},
	classGroupHeaderCompact: { padding: "4px 8px" },
	classGroupDisclosure: { color: tokens.colorTextFaint, fontSize: 10 },
	classGroupLabel: {
		minWidth: 0,
		overflow: "hidden",
		textOverflow: "ellipsis",
		whiteSpace: "nowrap"
	},
	classOptionActive: {
		borderColor: "rgba(124, 192, 255, 0.35)",
		backgroundColor: tokens.colorAccentWash,
		color: tokens.colorTextStrong
	},
	swatch: { width: 6, height: 6, flex: "0 0 auto", borderRadius: "50%" },
	list: {
		flex: "1 1 auto",
		minHeight: 0,
		overflowY: "auto",
		listStyle: "none",
		margin: 0,
		padding: 0,
		borderTopColor: tokens.colorBorder,
		borderTopStyle: "solid",
		borderTopWidth: 1
	},
	row: {
		width: "100%",
		display: "flex",
		alignItems: "center",
		justifyContent: "flex-start",
		gap: 8,
		borderStyle: "none",
		borderWidth: 0,
		borderBottomColor: tokens.colorBorder,
		borderBottomStyle: "solid",
		borderBottomWidth: 1,
		backgroundColor: { default: "transparent", ":hover": "rgba(255, 255, 255, 0.03)" },
		color: tokens.colorText,
		padding: "7px 10px 7px 22px",
		textAlign: "left",
		cursor: "pointer",
		fontSize: 12
	},
	rowCompact: { padding: "5px 8px 5px 18px" },
	rowSelected: {
		backgroundColor: "rgba(255, 255, 255, 0.07)",
		color: tokens.colorTextStrong
	},
	rowGlyph: { flex: "0 0 auto", color: tokens.colorTextFaint, fontSize: 11 },
	rowCopy: { display: "grid", gap: 2, minWidth: 0, flex: "1 1 auto" },
	rowLabel: { overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" },
	rowSecondary: {
		color: tokens.colorTextSubtle,
		overflow: "hidden",
		textOverflow: "ellipsis",
		whiteSpace: "nowrap"
	},
	badges: {
		display: "flex",
		flexWrap: "wrap",
		justifyContent: "flex-end",
		gap: 4,
		flex: "0 0 auto"
	},
	empty: {
		margin: 0,
		padding: "14px 14px",
		color: tokens.colorTextMuted,
		fontSize: 12,
		lineHeight: 1.5
	}
});
