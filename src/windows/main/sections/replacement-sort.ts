import {
  closestCenter,
  pointerWithin,
  type Active,
  type CollisionDetection,
  type KeyboardCoordinateGetter,
  type Over,
} from "@dnd-kit/core";

type ReplacementDragTarget =
  | { kind: "group"; groupId: string }
  | { kind: "rule"; groupId: string; index: number }
  | { kind: "destination"; groupId: string; hasVisibleRules: boolean };

export function replacementDragTarget(item: Pick<Active | Over, "data"> | null) {
  return item?.data.current?.replacement as ReplacementDragTarget | undefined;
}

function acceptsDrop(
  source: ReplacementDragTarget | undefined,
  target: ReplacementDragTarget | undefined,
  pointer = false,
) {
  if (!source || !target) return false;
  return source.kind === "group"
    ? target.kind === "group"
    : target.kind === "rule" ||
        (target.kind === "destination" &&
          target.groupId !== source.groupId &&
          (pointer || !target.hasVisibleRules));
}

export const replacementCollision: CollisionDetection = (args) => {
  const source = replacementDragTarget(args.active);
  const pointer = source?.kind === "rule" && args.pointerCoordinates !== null;
  const droppableContainers = args.droppableContainers.filter((item) =>
    acceptsDrop(source, replacementDragTarget(item), pointer),
  );
  const candidates = { ...args, droppableContainers };
  if (!pointer) return closestCenter(candidates);

  const rows = pointerWithin({
    ...candidates,
    droppableContainers: droppableContainers.filter(
      (item) => replacementDragTarget(item)?.kind === "rule",
    ),
  });
  return rows.length ? rows : pointerWithin(candidates);
};

export const replacementKeyboardCoordinates: KeyboardCoordinateGetter = (event, { context }) => {
  if (event.code !== "ArrowUp" && event.code !== "ArrowDown") return;
  event.preventDefault();
  const { active, over, collisionRect, droppableContainers, droppableRects } = context;
  if (!active || !collisionRect) return;

  const source = replacementDragTarget(active);
  const current = over?.rect ?? collisionRect;
  const direction = event.code === "ArrowDown" ? 1 : -1;
  let distance = Infinity;
  let next;
  for (const item of droppableContainers.getEnabled()) {
    if (!acceptsDrop(source, replacementDragTarget(item))) continue;
    const rect = droppableRects.get(item.id);
    if (!rect) continue;
    const offset = (rect.top - current.top) * direction;
    if (offset > 0 && offset < distance) {
      distance = offset;
      next = rect;
    }
  }
  if (next) {
    return {
      x: next.left + (next.width - collisionRect.width) / 2,
      y: next.top + (next.height - collisionRect.height) / 2,
    };
  }
};
