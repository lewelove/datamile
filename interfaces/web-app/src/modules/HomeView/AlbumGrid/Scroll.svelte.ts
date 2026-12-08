export class ScrollEngine {
  currentY: number = $state(0);
  targetSlot: number = $state(0);
  wheelAccumulator: number = 0;
  damping: number;
  threshold: number;

  constructor(damping: number = 0.3, threshold: number = 40) {
    this.damping = damping;
    this.threshold = threshold;
  }

  update(rowHeight: number, dpr: number = 1, dt: number = 1 / 60) {
    const idealTargetY = this.targetSlot * rowHeight;
    const snappedTargetY = Math.round(idealTargetY * dpr) / dpr;

    const diff = snappedTargetY - this.currentY;
    // `damping` is the share of the gap closed in one 60 Hz frame. Raising it to
    // `dt * 60` turns it into a rate, so the ease looks the same at any refresh rate.
    const blend = 1 - (1 - this.damping) ** (dt * 60);

    if (Math.abs(diff) < 0.01) {
      this.currentY = snappedTargetY;
    } else {
      this.currentY += diff * blend;
    }
  }

  handleWheel(e: WheelEvent, maxSlots: number) {
    this.wheelAccumulator += e.deltaY;

    if (Math.abs(this.wheelAccumulator) > this.threshold) {
      const direction = this.wheelAccumulator > 0 ? 1 : -1;
      const base = Math.round(this.targetSlot);

      this.targetSlot = Math.max(0, Math.min(base + direction, maxSlots));
      this.wheelAccumulator = 0;
    }
  }

  syncToSlot(slot: number) {
    this.targetSlot = slot;
  }
}
