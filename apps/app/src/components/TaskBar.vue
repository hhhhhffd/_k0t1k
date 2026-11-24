<script setup lang="ts">
import { AlertTriangle, Check, Loader } from '@lucide/vue'
import { computed, ref, watch } from 'vue'
import { t } from '../i18n'
import { useInstancesStore } from '../stores/instances'
import { useTasksStore } from '../stores/tasks'

const tasks = useTasksStore()
const instances = useInstancesStore()

const launching = computed(() => tasks.tasks.some((task) => task.task.startsWith('launch:') && !task.finished && !task.error))
// Latched when a launch begins: the instance's last-played time may be written while it still runs.
const firstLaunch = ref(false)
watch(launching, (now) => {
  firstLaunch.value = now && instances.loaded && instances.instances.every((i) => !i.lastPlayed)
})

function etaText(id: string) {
  const secs = tasks.etaSecs(id)
  if (secs === null) return ''
  return secs < 90 ? t.tasks.etaSeconds(Math.max(5, Math.round(secs / 5) * 5)) : t.tasks.etaMinutes(Math.round(secs / 60))
}
</script>

<template>
  <section v-if="tasks.tasks.length" class="relative z-[45] max-h-40 shrink-0 overflow-y-auto border-t border-line bg-surface px-4 py-1" :aria-label="t.tasks.title">
    <ul class="divide-y divide-line">
      <li v-for="task in tasks.tasks" :key="task.task" class="flex items-start gap-2.5 py-2">
        <AlertTriangle v-if="task.error" :size="15" class="mt-0.5 shrink-0 text-danger" />
        <Check v-else-if="task.finished" :size="15" class="mt-0.5 shrink-0 text-ok" />
        <Loader v-else :size="15" class="mt-0.5 shrink-0 text-accent motion-safe:animate-spin" />
        <div class="min-w-0 flex-1">
          <div class="flex flex-wrap items-baseline justify-between gap-x-3">
            <p class="min-w-0 break-words font-medium">{{ task.title ?? t.tasks.title }}</p>
            <span v-if="task.total > 0 && !task.finished && !task.error" class="text-[12px] text-muted tabular-nums">
              {{ Math.min(task.done, task.total).toLocaleString() }} / {{ task.total.toLocaleString() }}
              <span v-if="etaText(task.task)"> · {{ etaText(task.task) }}</span>
            </span>
          </div>
          <p class="break-words text-[12px]" :class="task.error ? 'text-danger' : 'text-muted'">{{ task.finished && task.task.startsWith('mod-dependencies:') ? t.modCompat.repairChecked : task.stage }}</p>
          <div
            v-if="!task.finished && !task.error"
            class="mt-1.5 h-1 overflow-hidden rounded-full bg-raised"
            role="progressbar"
            :aria-label="task.title ?? t.tasks.title"
            :aria-valuenow="task.total > 0 ? Math.min(task.done, task.total) : undefined"
            :aria-valuemax="task.total > 0 ? task.total : undefined"
          >
            <div v-if="task.total > 0" class="h-full rounded-full bg-accent motion-safe:transition-[width]" :style="{ width: `${Math.min(100, (task.done / task.total) * 100)}%` }" />
            <div v-else class="indeterminate h-full w-1/4 rounded-full bg-accent" />
          </div>
        </div>
      </li>
    </ul>
    <p v-if="firstLaunch && launching" class="pb-1 text-[12px] text-muted">{{ t.tasks.firstLaunch }}</p>
  </section>
</template>

<style scoped>
@media (prefers-reduced-motion: no-preference) {
  .indeterminate { animation: task-sweep 1.6s ease-in-out infinite; }
}
@keyframes task-sweep {
  from { transform: translateX(-100%); }
  to { transform: translateX(400%); }
}
</style>
