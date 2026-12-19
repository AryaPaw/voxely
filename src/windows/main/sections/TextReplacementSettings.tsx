import { useCallback, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import {
  DndContext,
  DragOverlay,
  KeyboardSensor,
  PointerSensor,
  closestCenter,
  useDroppable,
  useSensor,
  useSensors,
  type DragEndEvent,
} from "@dnd-kit/core";
import {
  SortableContext,
  arrayMove,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  CaseSensitive,
  ChevronDown,
  ChevronUp,
  Copy,
  GripVertical,
  Plus,
  Trash2,
  X,
} from "lucide-react";
import type { AppSettings, ReplacementGroup, TextReplacementRule } from "../../../lib/api";
import type { Messages } from "../../../lib/i18n";
import { replacementPattern } from "../../../lib/replacement-pattern";
import russianFormalRules from "../../../lib/text-replacement-presets.json";
import { Button } from "../../../components/ui/button";
import { Input } from "../../../components/ui/input";
import { SimpleSelect } from "../../../components/ui/simple-select";
import { Switch } from "../../../components/ui/switch";
import { Tooltip, TooltipContent, TooltipTrigger } from "../../../components/ui/tooltip";

import { PageHeader } from "../../../components/settings/PageHeader";
import { SECTION_ICONS } from "../sectionNav";
import { RegexRuleEditor } from "./RegexRuleEditor";
import { ReplacementField } from "./ReplacementField";
import { WordFormsEditor } from "./WordFormsEditor";
import {
  replacementCollision,
  replacementDragTarget,
  replacementKeyboardCoordinates,
} from "./replacement-sort";
import {
  AlertDialog,
  AlertDialogTrigger,
  AlertDialogContent,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogCancel,
  AlertDialogAction,
} from "../../../components/ui/alert-dialog";

const RULE_LIMIT = 100;
const GROUP_LIMIT = 20;

function hasReplacementText(text: string) {
  // Match Rust str::trim: U+FEFF is text, while Unicode whitespace is empty.
  return /[^\p{White_Space}]/u.test(text);
}

function hasRuleText(rule: TextReplacementRule) {
  return Boolean(
    hasReplacementText(rule.from) ||
    hasReplacementText(rule.regex ?? "") ||
    hasReplacementText(rule.to) ||
    rule.alternatives?.some(hasReplacementText) ||
    rule.wordForms?.some(hasReplacementText),
  );
}

function useReplacementSortSensors(coordinateGetter = sortableKeyboardCoordinates) {
  return useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter }),
  );
}

function replacementGroupName(group: ReplacementGroup, copy: Messages) {
  if (group.presetId !== null) return copy.textReplacementRussianPreset;
  return group.name === "Custom" && group.id.startsWith("legacy-")
    ? copy.replacementCustomName
    : group.name;
}

type RuleOrder = { ids: string[]; rules: TextReplacementRule[] };

function sameRule(rule: TextReplacementRule, other: TextReplacementRule) {
  return (
    rule === other ||
    (rule.from === other.from &&
      rule.to === other.to &&
      rule.caseSensitive === other.caseSensitive &&
      (rule.regex ?? null) === (other.regex ?? null) &&
      (rule.wordForms?.length ?? 0) === (other.wordForms?.length ?? 0) &&
      (rule.wordForms?.every((value, index) => value === other.wordForms?.[index]) ?? true) &&
      (rule.alternatives?.length ?? 0) === (other.alternatives?.length ?? 0) &&
      (rule.alternatives?.every((value, index) => value === other.alternatives?.[index]) ?? true))
  );
}

function matchesRuleOrder(group: ReplacementGroup, order: RuleOrder | undefined) {
  return (
    order &&
    (group.rules?.length ?? 0) === order.rules.length &&
    (group.rules?.every((rule, index) => sameRule(rule, order.rules[index])) ?? true)
  );
}

function ruleOrdersFor(groups: ReplacementGroup[], previous = new Map<string, RuleOrder>()) {
  return new Map(
    groups.map((group) => {
      const current = previous.get(group.id);
      const rules = group.rules ?? [];
      return [
        group.id,
        // A rejected save or an import can replace rows. Previous activators and
        // dialogs must never be rebound to different rules at those positions.
        current && matchesRuleOrder(group, current)
          ? current
          : { rules, ids: rules.map(() => crypto.randomUUID()) },
      ];
    }),
  );
}

function ReplacementDeleteButton({
  copy,
  label,
  confirmation,
  onRemove,
  focusTarget,
  children,
}: {
  copy: Messages;
  label: string;
  confirmation: { title: string; description: string } | null;
  onRemove: () => void;
  focusTarget: RefObject<HTMLElement | null>;
  children: ReactNode;
}) {
  const removed = useRef(false);
  const trigger = (
    <Button
      type="button"
      variant="ghost"
      size="icon-sm"
      className="text-muted-foreground hover:text-destructive"
      aria-label={label}
      onClick={
        confirmation
          ? undefined
          : () => {
              onRemove();
              focusTarget.current?.focus({ preventScroll: true });
            }
      }
    >
      {children}
    </Button>
  );
  if (!confirmation) return trigger;

  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>{trigger}</AlertDialogTrigger>
      <AlertDialogContent
        onCloseAutoFocus={(event) => {
          if (!removed.current) return;
          event.preventDefault();
          focusTarget.current?.focus({ preventScroll: true });
        }}
      >
        <AlertDialogHeader>
          <AlertDialogTitle className="min-w-0 wrap-anywhere">
            {confirmation.title}
          </AlertDialogTitle>
          <AlertDialogDescription className="min-w-0 wrap-anywhere">
            {confirmation.description}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{copy.cancel}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            onClick={() => {
              removed.current = true;
              onRemove();
            }}
          >
            {copy.delete}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function TextReplacementSettings({
  settings,
  copy,
  onChange,
}: {
  settings: AppSettings;
  copy: Messages;
  onChange: (patch: Partial<AppSettings>) => void;
}) {
  const value = settings.textReplacements;
  const enabledSwitchRef = useRef<HTMLButtonElement>(null);
  const groups = value.groups;
  const [ruleOrders, setRuleOrders] = useState(() => ruleOrdersFor(groups));
  if (
    ruleOrders.size !== groups.length ||
    groups.some((group) => !matchesRuleOrder(group, ruleOrders.get(group.id)))
  ) {
    setRuleOrders(ruleOrdersFor(groups, ruleOrders));
  }
  const [groupVisibility, setGroupVisibility] = useState(new Map<string, boolean>());
  const [draggedRule, setDraggedRule] = useState<TextReplacementRule | null>(null);
  const dropApplied = useRef(false);
  const customGroupCount = groups.filter((group) => group.presetId === null).length;
  const count = groups.reduce((sum, group) => sum + (group.rules?.length ?? 0), 0);
  const sensors = useReplacementSortSensors(replacementKeyboardCoordinates);
  function update(next: ReplacementGroup[]) {
    onChange({ textReplacements: { ...value, groups: next } });
  }
  function addGroup() {
    if (customGroupCount >= GROUP_LIMIT) return;
    update([
      ...groups,
      {
        id: crypto.randomUUID(),
        name: copy.replacementCustomName,
        enabled: true,
        presetId: null,
        rules: [],
      },
    ]);
  }
  function changeRules(changes: [string, RuleOrder][]) {
    const orders = new Map(changes);
    setRuleOrders(new Map([...ruleOrders, ...changes]));
    update(
      groups.map((group) => {
        const order = orders.get(group.id);
        return order ? { ...group, rules: order.rules } : group;
      }),
    );
  }
  function moveItem({ active, over }: DragEndEvent) {
    setDraggedRule(null);
    dropApplied.current = false;
    if (!over || active.id === over.id) return;
    const source = replacementDragTarget(active);
    const target = replacementDragTarget(over);
    if (!source || !target) return;
    const from = groups.findIndex((group) => group.id === source.groupId);
    const to = groups.findIndex((group) => group.id === target.groupId);
    if (from < 0 || to < 0) return;
    if (source.kind === "group" && target.kind === "group") {
      update(arrayMove(groups, from, to));
      dropApplied.current = true;
      return;
    }
    if (source.kind !== "rule" || target.kind === "group") return;
    const sourceGroup = groups[from];
    const targetGroup = groups[to];
    if (sourceGroup.presetId !== null || targetGroup.presetId !== null) return;
    const sourceRules = sourceGroup.rules ?? [];
    const targetRules = targetGroup.rules ?? [];
    const sourceIds = ruleOrders.get(source.groupId)?.ids ?? [];
    const targetIds = ruleOrders.get(target.groupId)?.ids ?? [];
    const rule = sourceRules[source.index];
    if (
      !rule ||
      !draggedRule ||
      !sameRule(rule, draggedRule) ||
      sourceIds[source.index] !== active.id
    )
      return;
    if (target.kind === "rule" && targetIds[target.index] !== over.id) return;

    if (from === to) {
      if (target.kind !== "rule") return;
      changeRules([
        [
          source.groupId,
          {
            rules: arrayMove(sourceRules, source.index, target.index),
            ids: arrayMove(sourceIds, source.index, target.index),
          },
        ],
      ]);
      dropApplied.current = true;
      return;
    }

    const insertion = target.kind === "rule" ? target.index : targetRules.length;
    const nextRules = [...targetRules.slice(0, insertion), rule, ...targetRules.slice(insertion)];
    const nextIds = [
      ...targetIds.slice(0, insertion),
      sourceIds[source.index],
      ...targetIds.slice(insertion),
    ];
    setGroupVisibility(new Map(groupVisibility).set(target.groupId, true));
    changeRules([
      [
        source.groupId,
        {
          rules: sourceRules.filter((_, index) => index !== source.index),
          ids: sourceIds.filter((_, index) => index !== source.index),
        },
      ],
      [target.groupId, { rules: nextRules, ids: nextIds }],
    ]);
    dropApplied.current = true;
  }
  function describeDestination(sourceGroupId: string, targetGroupId: string, index?: number) {
    if (sourceGroupId === targetGroupId && index !== undefined) {
      return copy.textReplacementDragPosition.replace("{index}", String(index + 1));
    }
    const group = groups.find((item) => item.id === targetGroupId);
    if (group) {
      return copy.textReplacementDragGroupTarget.replace("{name}", () =>
        replacementGroupName(group, copy),
      );
    }
  }
  return (
    <div>
      <PageHeader icon={SECTION_ICONS.filters} title={copy.textReplacementsTitle} />
      <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
        <label className="flex items-center gap-2 text-sm">
          <Switch
            ref={enabledSwitchRef}
            checked={value.enabled}
            onCheckedChange={(enabled) => onChange({ textReplacements: { ...value, enabled } })}
            aria-label={copy.textReplacementsEnabled}
          />
          {copy.textReplacementsEnabled}
        </label>
        <Button size="sm" onClick={addGroup} disabled={customGroupCount >= GROUP_LIMIT}>
          <Plus />
          {copy.replacementAddGroup}
        </Button>
      </div>
      <DndContext
        accessibility={{
          screenReaderInstructions: { draggable: copy.textReplacementDragInstructions },
          announcements: {
            onDragStart: ({ active }) => {
              const source = replacementDragTarget(active);
              if (source?.kind === "rule") {
                return copy.textReplacementDragPicked.replace("{index}", String(source.index + 1));
              }
              return copy.replacementGroupPicked.replace(
                "{index}",
                String(groups.findIndex((group) => group.id === source?.groupId) + 1),
              );
            },
            onDragOver: ({ active, over }) => {
              const source = replacementDragTarget(active);
              const target = replacementDragTarget(over);
              if (!source || !target) return;
              if (target.kind === "group") {
                return copy.replacementGroupPosition.replace(
                  "{index}",
                  String(groups.findIndex((group) => group.id === target.groupId) + 1),
                );
              }
              return describeDestination(
                source.groupId,
                target.groupId,
                target.kind === "rule" ? target.index : undefined,
              );
            },
            onDragEnd: ({ active }) =>
              replacementDragTarget(active)?.kind === "rule"
                ? dropApplied.current
                  ? copy.textReplacementDragDone
                  : copy.textReplacementDragCancelled
                : dropApplied.current
                  ? copy.replacementGroupDone
                  : copy.replacementGroupCancelled,
            onDragCancel: ({ active }) =>
              replacementDragTarget(active)?.kind === "rule"
                ? copy.textReplacementDragCancelled
                : copy.replacementGroupCancelled,
          },
        }}
        sensors={sensors}
        collisionDetection={replacementCollision}
        onDragStart={({ active }) => {
          const source = replacementDragTarget(active);
          if (source?.kind === "rule") {
            const group = groups.find((item) => item.id === source.groupId);
            setDraggedRule(group?.rules?.[source.index] ?? null);
          }
        }}
        onDragEnd={moveItem}
        onDragCancel={() => setDraggedRule(null)}
      >
        <SortableContext
          items={groups.map((group) => `group:${group.id}`)}
          strategy={verticalListSortingStrategy}
        >
          <div className="space-y-3">
            {groups.map((group) => (
              <ReplacementGroupCard
                key={group.id}
                group={group}
                ids={ruleOrders.get(group.id)?.ids ?? []}
                copy={copy}
                open={groupVisibility.get(group.id) ?? group.presetId === null}
                onToggle={(open) =>
                  setGroupVisibility(new Map(groupVisibility).set(group.id, open))
                }
                canAdd={count < RULE_LIMIT}
                canCopy={
                  customGroupCount < GROUP_LIMIT && count + russianFormalRules.length <= RULE_LIMIT
                }
                onChange={(next) =>
                  update(groups.map((item) => (item.id === group.id ? next : item)))
                }
                onRulesChange={(rules, ids) => changeRules([[group.id, { rules, ids }]])}
                onRemove={() => {
                  const visibility = new Map(groupVisibility);
                  visibility.delete(group.id);
                  setGroupVisibility(visibility);
                  update(groups.filter((item) => item.id !== group.id));
                }}
                deleteFocusTarget={enabledSwitchRef}
                onCopy={() => {
                  const clone: ReplacementGroup = {
                    id: crypto.randomUUID(),
                    name: `${copy.textReplacementRussianPreset} (${copy.replacementCopySuffix})`,
                    enabled: true,
                    presetId: null,
                    rules: russianFormalRules.map((rule) => ({ ...rule })),
                  };
                  const next = groups.flatMap((item) =>
                    item.id === group.id ? [{ ...item, enabled: false }, clone] : [item],
                  );
                  onChange({ textReplacements: { enabled: true, groups: next } });
                }}
              />
            ))}
          </div>
        </SortableContext>
        <DragOverlay dropAnimation={null}>
          {draggedRule && (
            <div
              aria-hidden="true"
              className="flex items-center gap-2 rounded-lg border border-border bg-popover px-3 py-2 text-sm text-popover-foreground shadow-lg"
            >
              <GripVertical className="size-4 shrink-0 text-muted-foreground" />
              <span className="truncate">
                {draggedRule.regex ||
                  draggedRule.wordForms?.[0] ||
                  draggedRule.from ||
                  draggedRule.alternatives?.find(hasReplacementText) ||
                  draggedRule.to ||
                  copy.textReplacementFindLabel}
              </span>
            </div>
          )}
        </DragOverlay>
      </DndContext>
      <Button
        className="mt-4"
        variant="outline"
        size="sm"
        onClick={addGroup}
        disabled={customGroupCount >= GROUP_LIMIT}
      >
        <Plus />
        {copy.replacementAddGroup}
      </Button>
    </div>
  );
}

function ReplacementGroupCard({
  group,
  ids,
  copy,
  open,
  onToggle,
  canAdd,
  canCopy,
  onChange,
  onRulesChange,
  onRemove,
  deleteFocusTarget,
  onCopy,
}: {
  group: ReplacementGroup;
  ids: string[];
  copy: Messages;
  open: boolean;
  onToggle: (open: boolean) => void;
  canAdd: boolean;
  canCopy: boolean;
  onChange: (group: ReplacementGroup) => void;
  onRulesChange: (rules: TextReplacementRule[], ids: string[]) => void;
  onRemove: () => void;
  deleteFocusTarget: RefObject<HTMLButtonElement | null>;
  onCopy: () => void;
}) {
  const system = group.presetId !== null;
  const displayName = replacementGroupName(group, copy);
  const [name, setName] = useState(displayName);
  const groupNameRef = useRef<HTMLInputElement>(null);
  const [previousName, setPreviousName] = useState(displayName);
  if (previousName !== displayName) {
    setPreviousName(displayName);
    setName(displayName);
  }
  const {
    attributes,
    listeners,
    setNodeRef,
    setActivatorNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({
    id: `group:${group.id}`,
    data: { replacement: { kind: "group", groupId: group.id } },
  });
  const { setNodeRef: setDestinationRef, isOver } = useDroppable({
    id: `rule-destination:${group.id}`,
    disabled: system,
    data: {
      replacement: {
        kind: "destination",
        groupId: group.id,
        hasVisibleRules: open && Boolean(group.rules?.length),
      },
    },
  });
  const setGroupRef = useCallback(
    (node: HTMLElement | null) => {
      setNodeRef(node);
      setDestinationRef(node);
    },
    [setNodeRef, setDestinationRef],
  );
  return (
    <section
      ref={setGroupRef}
      aria-label={displayName}
      style={{ transform: CSS.Transform.toString(transform), transition }}
      className={`overflow-hidden rounded-xl border bg-card ${isOver ? "border-ring" : "border-border"} ${isDragging ? "relative z-10 shadow-lg" : ""}`}
    >
      <div
        className={`flex flex-wrap items-center gap-2 p-3 ${isOver ? "bg-accent ring-1 ring-ring ring-inset" : ""}`}
      >
        <Button
          ref={setActivatorNodeRef}
          variant="ghost"
          size="icon-sm"
          className="touch-none cursor-grab"
          aria-label={copy.replacementDragGroup.replace("{name}", displayName)}
          {...attributes}
          {...listeners}
        >
          <GripVertical />
        </Button>
        <Switch
          aria-label={copy.replacementToggleGroup.replace("{name}", displayName)}
          checked={group.enabled}
          onCheckedChange={(enabled) => onChange({ ...group, enabled })}
        />
        {system ? (
          <span className="min-w-0 flex-1 text-sm font-medium">{displayName}</span>
        ) : (
          <Input
            ref={groupNameRef}
            className="min-w-28 flex-1"
            aria-label={copy.replacementGroupName}
            maxLength={80}
            value={name}
            onChange={(event) => setName(event.target.value)}
            onBlur={() => {
              const next = name.trim();
              if (next && next !== displayName) onChange({ ...group, name: next });
              else setName(displayName);
            }}
          />
        )}
        <span className="text-xs text-muted-foreground">
          {system ? copy.replacementSystem : copy.replacementCustom}
        </span>
        <span className="text-xs tabular-nums text-muted-foreground">
          {system ? russianFormalRules.length : (group.rules?.length ?? 0)}
        </span>
        {system ? (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={copy.replacementCopy}
            title={copy.replacementCopy}
            disabled={!canCopy}
            onClick={onCopy}
          >
            <Copy />
          </Button>
        ) : (
          <ReplacementDeleteButton
            copy={copy}
            label={copy.replacementDeleteGroup}
            confirmation={
              group.rules?.some(hasRuleText)
                ? {
                    title: copy.replacementDeleteConfirm.replace("{name}", () => displayName),
                    description: copy.replacementDeleteHint,
                  }
                : null
            }
            onRemove={onRemove}
            focusTarget={deleteFocusTarget}
          >
            <Trash2 />
          </ReplacementDeleteButton>
        )}
        <Button
          variant="ghost"
          size="icon-sm"
          aria-expanded={open}
          aria-label={open ? copy.replacementHideRules : copy.replacementShowRules}
          onClick={() => onToggle(!open)}
        >
          {open ? <ChevronUp /> : <ChevronDown />}
        </Button>
      </div>
      {open ? (
        <div className="border-t border-border p-3">
          {system ? (
            <>
              <p className="mb-3 text-xs text-muted-foreground">{copy.replacementSystemHint}</p>
              <dl className="grid grid-cols-2 gap-x-4 gap-y-2 text-sm">
                {russianFormalRules.map((rule) => (
                  <div key={rule.from} className="contents">
                    <dt>{rule.from}</dt>
                    <dd>{rule.to}</dd>
                  </div>
                ))}
              </dl>
            </>
          ) : (
            <CustomRules
              groupId={group.id}
              rules={group.rules ?? []}
              ids={ids}
              copy={copy}
              canAdd={canAdd}
              deleteFocusTarget={groupNameRef}
              onChange={onRulesChange}
            />
          )}
        </div>
      ) : null}
    </section>
  );
}

function CustomRules({
  groupId,
  rules,
  ids,
  copy,
  canAdd,
  deleteFocusTarget,
  onChange,
}: {
  groupId: string;
  rules: TextReplacementRule[];
  ids: string[];
  copy: Messages;
  canAdd: boolean;
  deleteFocusTarget: RefObject<HTMLInputElement | null>;
  onChange: (rules: TextReplacementRule[], ids: string[]) => void;
}) {
  function add() {
    if (canAdd) {
      onChange(
        [...rules, { from: "", to: "", caseSensitive: false }],
        [...ids, crypto.randomUUID()],
      );
    }
  }
  const addButton = (
    <Button type="button" variant="outline" size="sm" disabled={!canAdd} onClick={add}>
      <Plus />
      {copy.textReplacementAddRule}
    </Button>
  );
  return (
    <>
      <div className="mb-3">{addButton}</div>
      {rules.length ? (
        <>
          <div
            aria-hidden="true"
            className={`${replacementRuleGrid} px-1 pb-2 text-xs text-muted-foreground`}
          >
            <span />
            <span>{copy.textReplacementFindLabel}</span>
            <span className="col-start-4">{copy.textReplacementReplaceLabel}</span>
          </div>
          <SortableContext items={ids} strategy={verticalListSortingStrategy}>
            <ol className="space-y-1">
              {rules.map((rule, index) => (
                <ReplacementRow
                  key={ids[index]}
                  id={ids[index]}
                  groupId={groupId}
                  rule={rule}
                  index={index}
                  copy={copy}
                  deleteFocusTarget={deleteFocusTarget}
                  onChange={(patch) =>
                    onChange(
                      rules.map((item, i) => (i === index ? { ...item, ...patch } : item)),
                      ids,
                    )
                  }
                  onRemove={() =>
                    onChange(
                      rules.filter((_, i) => i !== index),
                      ids.filter((_, i) => i !== index),
                    )
                  }
                />
              ))}
            </ol>
          </SortableContext>
          <div className="mt-3">{addButton}</div>
        </>
      ) : (
        <p className="py-3 text-sm text-muted-foreground">{copy.textReplacementEmpty}</p>
      )}
    </>
  );
}

const replacementRuleGrid =
  "grid grid-cols-[1.75rem_minmax(0,1fr)_1.75rem_minmax(0,1fr)_3.75rem_1.75rem_1.75rem] gap-2";
const replacementSearchRow = "col-span-3 grid min-w-0 grid-cols-subgrid items-start";

function ReplacementRow({
  id,
  groupId,
  rule,
  index,
  copy,
  deleteFocusTarget,
  onChange,
  onRemove,
}: {
  id: string;
  groupId: string;
  rule: TextReplacementRule;
  index: number;
  copy: Messages;
  deleteFocusTarget: RefObject<HTMLInputElement | null>;
  onChange: (patch: Partial<TextReplacementRule>) => void;
  onRemove: () => void;
}) {
  const alternatives = rule.alternatives ?? [];
  const regex = rule.regex ?? null;
  const wordForms = rule.wordForms ?? null;
  const [regexDraft, setRegexDraft] = useState<string | null>(null);
  const [formsDraft, setFormsDraft] = useState<string | null>(null);
  const editingMode = regexDraft !== null || formsDraft !== null;
  const showRegex = regex !== null || regexDraft !== null;
  const showForms = wordForms !== null || formsDraft !== null;
  const showText = !showRegex && !showForms;
  const regexExamples = useMemo(
    () => [rule.from, ...(rule.alternatives ?? [])].filter(hasReplacementText),
    [rule.from, rule.alternatives],
  );
  const ruleNumber = String(index + 1);
  const [variantIds, setVariantIds] = useState<string[]>(() =>
    alternatives.map(() => crypto.randomUUID()),
  );
  if (variantIds.length !== alternatives.length) {
    setVariantIds(alternatives.map((_, i) => variantIds[i] ?? crypto.randomUUID()));
  }
  const primaryInputRef = useRef<HTMLTextAreaElement>(null);
  const modeTriggerRef = useRef<HTMLButtonElement>(null);
  const sensors = useReplacementSortSensors();
  const {
    attributes,
    listeners,
    setNodeRef,
    setActivatorNodeRef,
    transform,
    transition,
    isDragging,
    isOver,
  } = useSortable({
    id,
    disabled: { draggable: editingMode },
    data: { replacement: { kind: "rule", groupId, index } },
  });
  return (
    <li
      ref={setNodeRef}
      style={{ transform: CSS.Transform.toString(transform), transition }}
      className={`relative ${replacementRuleGrid} items-start rounded-lg p-1 transition-colors hover:bg-muted/50 ${isDragging ? "opacity-40" : isOver ? "ring-1 ring-ring ring-inset" : ""}`}
    >
      <div className="col-span-3 grid min-w-0 grid-cols-subgrid gap-y-1">
        <div className={replacementSearchRow}>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            ref={setActivatorNodeRef}
            className="touch-none cursor-grab text-muted-foreground active:cursor-grabbing"
            aria-label={copy.textReplacementDrag.replace("{index}", ruleNumber)}
            {...attributes}
            {...listeners}
            disabled={editingMode}
          >
            <GripVertical />
          </Button>
          {showRegex ? (
            <RegexRuleEditor
              pattern={regex}
              draft={regexDraft}
              caseSensitive={rule.caseSensitive}
              examples={regexExamples}
              fieldLabel={
                regex === null
                  ? copy.textReplacementRegexPattern
                  : copy.textReplacementRegexSaved.replace("{index}", ruleNumber)
              }
              copy={copy}
              onDraftChange={(value) => setRegexDraft(value === regex ? null : value)}
              onApply={(pattern, terms) => {
                onChange(
                  terms
                    ? { regex: null, from: terms[0], alternatives: terms.slice(1) }
                    : { regex: pattern },
                );
                setRegexDraft(null);
                if (pattern === null) {
                  requestAnimationFrame(() =>
                    primaryInputRef.current?.focus({ preventScroll: true }),
                  );
                }
              }}
              onClose={() => {
                setRegexDraft(null);
                if (regex === null) {
                  requestAnimationFrame(() =>
                    modeTriggerRef.current?.focus({ preventScroll: true }),
                  );
                }
              }}
            />
          ) : showForms ? (
            <WordFormsEditor
              forms={wordForms}
              draft={formsDraft}
              base={rule.from}
              label={copy.textReplacementFormsField.replace("{index}", ruleNumber)}
              copy={copy}
              onDraftChange={(value) =>
                setFormsDraft(value === wordForms?.join("\n") ? null : value)
              }
              onApply={(forms) => {
                onChange({ wordForms: forms });
                setFormsDraft(null);
                if (forms === null) {
                  requestAnimationFrame(() =>
                    primaryInputRef.current?.focus({ preventScroll: true }),
                  );
                }
              }}
              onCancel={() => {
                setFormsDraft(null);
                if (wordForms === null) {
                  requestAnimationFrame(() =>
                    modeTriggerRef.current?.focus({ preventScroll: true }),
                  );
                }
              }}
            />
          ) : (
            <ReplacementField
              ref={primaryInputRef}
              aria-label={copy.textReplacementFrom.replace("{index}", ruleNumber)}
              placeholder={copy.textReplacementFindLabel}
              value={rule.from}
              onChange={(from) => onChange({ from })}
            />
          )}
          {showText && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={copy.textReplacementAddVariant}
              title={copy.textReplacementAddVariant}
              disabled={alternatives.length >= 7}
              onClick={() => {
                setVariantIds([...variantIds, crypto.randomUUID()]);
                onChange({ alternatives: [...alternatives, ""] });
              }}
            >
              <Plus />
            </Button>
          )}
        </div>
        {showText && alternatives.length > 0 && (
          <DndContext
            sensors={sensors}
            collisionDetection={closestCenter}
            onDragEnd={({ active, over }) => {
              if (!over || active.id === over.id) return;
              const from = variantIds.indexOf(String(active.id));
              const to = variantIds.indexOf(String(over.id));
              if (from < 0 || to < 0) return;
              setVariantIds(arrayMove(variantIds, from, to));
              onChange({ alternatives: arrayMove(alternatives, from, to) });
            }}
            accessibility={{
              screenReaderInstructions: { draggable: copy.textReplacementDragInstructions },
              announcements: {
                onDragStart: ({ active }) =>
                  copy.textReplacementVariantDragPicked.replace(
                    "{variant}",
                    String(variantIds.indexOf(String(active.id)) + 2),
                  ),
                onDragOver: ({ over }) =>
                  over
                    ? copy.textReplacementVariantDragPosition.replace(
                        "{variant}",
                        String(variantIds.indexOf(String(over.id)) + 2),
                      )
                    : undefined,
                onDragEnd: ({ over }) =>
                  over ? copy.textReplacementVariantDragDone : copy.textReplacementDragCancelled,
                onDragCancel: () => copy.textReplacementDragCancelled,
              },
            }}
          >
            <SortableContext items={variantIds} strategy={verticalListSortingStrategy}>
              <div className="col-span-3 grid grid-cols-subgrid gap-y-1">
                {alternatives.map((variant, variantIndex) => (
                  <SearchVariantRow
                    key={variantIds[variantIndex]}
                    id={variantIds[variantIndex]}
                    variant={variant}
                    variantNumber={String(variantIndex + 2)}
                    ruleNumber={ruleNumber}
                    copy={copy}
                    canReorder={alternatives.length > 1}
                    focusTarget={primaryInputRef}
                    onChange={(text) =>
                      onChange({
                        alternatives: alternatives.map((item, i) =>
                          i === variantIndex ? text : item,
                        ),
                      })
                    }
                    onRemove={() => {
                      setVariantIds(variantIds.filter((_, i) => i !== variantIndex));
                      onChange({
                        alternatives: alternatives.filter((_, i) => i !== variantIndex),
                      });
                    }}
                  />
                ))}
              </div>
            </SortableContext>
          </DndContext>
        )}
      </div>
      <ReplacementField
        aria-label={copy.textReplacementTo.replace("{index}", String(index + 1))}
        placeholder={copy.textReplacementReplaceLabel}
        value={rule.to}
        onChange={(to) => onChange({ to })}
      />
      {!showText ? (
        <span className="self-start pt-2 text-center text-xs text-muted-foreground">
          {showRegex ? "Regex" : copy.textReplacementFormsShort}
        </span>
      ) : (
        <SimpleSelect
          ref={modeTriggerRef}
          size="sm"
          className="min-w-0 px-1 text-xs [&_svg]:size-3"
          aria-label={copy.textReplacementSearchMode.replace("{index}", ruleNumber)}
          value="text"
          options={[
            { value: "text", label: copy.textReplacementPlainMode },
            { value: "forms", label: copy.textReplacementFormsMode },
            { value: "regex", label: copy.textReplacementRegexMode },
          ]}
          onValueChange={(mode) => {
            if (mode === "regex") setRegexDraft(replacementPattern(regexExamples));
            if (mode === "forms") setFormsDraft(regexExamples.join("\n"));
          }}
        />
      )}
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            type="button"
            variant={rule.caseSensitive ? "secondary" : "ghost"}
            size="icon-sm"
            className={rule.caseSensitive ? "text-primary-text" : "text-muted-foreground"}
            aria-label={`${copy.textReplacementCaseSensitive}, ${index + 1}`}
            aria-pressed={rule.caseSensitive}
            disabled={editingMode}
            onClick={() => onChange({ caseSensitive: !rule.caseSensitive })}
          >
            <CaseSensitive />
          </Button>
        </TooltipTrigger>
        <TooltipContent>{copy.textReplacementCaseSensitive}</TooltipContent>
      </Tooltip>
      <ReplacementDeleteButton
        copy={copy}
        label={copy.textReplacementRemove.replace("{index}", ruleNumber)}
        confirmation={
          hasRuleText(rule)
            ? {
                title: copy.textReplacementDeleteRule.replace("{index}", ruleNumber),
                description: copy.textReplacementDeleteRuleHint,
              }
            : null
        }
        onRemove={onRemove}
        focusTarget={deleteFocusTarget}
      >
        <Trash2 />
      </ReplacementDeleteButton>
    </li>
  );
}

function SearchVariantRow({
  id,
  variant,
  variantNumber,
  ruleNumber,
  copy,
  canReorder,
  focusTarget,
  onChange,
  onRemove,
}: {
  id: string;
  variant: string;
  variantNumber: string;
  ruleNumber: string;
  copy: Messages;
  canReorder: boolean;
  focusTarget: RefObject<HTMLTextAreaElement | null>;
  onChange: (text: string) => void;
  onRemove: () => void;
}) {
  const {
    attributes,
    listeners,
    setNodeRef,
    setActivatorNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id });

  return (
    <div
      ref={setNodeRef}
      className={`relative rounded-md ${replacementSearchRow} ${isDragging ? "z-10 bg-muted shadow-md" : ""}`}
      style={{ transform: CSS.Transform.toString(transform), transition }}
    >
      {canReorder && (
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          ref={setActivatorNodeRef}
          className="touch-none cursor-grab text-muted-foreground active:cursor-grabbing"
          aria-label={copy.textReplacementVariantDrag
            .replace("{index}", ruleNumber)
            .replace("{variant}", variantNumber)}
          {...attributes}
          {...listeners}
        >
          <GripVertical />
        </Button>
      )}
      <ReplacementField
        className="col-start-2"
        aria-label={copy.textReplacementVariant
          .replace("{index}", ruleNumber)
          .replace("{variant}", variantNumber)}
        placeholder={copy.textReplacementFindLabel}
        value={variant}
        onChange={onChange}
      />
      <ReplacementDeleteButton
        copy={copy}
        label={copy.textReplacementRemoveVariant
          .replace("{index}", ruleNumber)
          .replace("{variant}", variantNumber)}
        confirmation={
          hasReplacementText(variant)
            ? {
                title: copy.textReplacementDeleteVariant,
                description: copy.textReplacementDeleteVariantHint.replace(
                  "{value}",
                  () => variant,
                ),
              }
            : null
        }
        onRemove={onRemove}
        focusTarget={focusTarget}
      >
        <X />
      </ReplacementDeleteButton>
    </div>
  );
}
