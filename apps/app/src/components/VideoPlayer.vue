<script setup lang="ts">
import { ExternalLink, Film, LoaderCircle } from '@lucide/vue'
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { t } from '../i18n'

defineProps<{ src: string; title: string }>()
const emit = defineEmits<{ openExternal: [] }>()
const video = ref<HTMLVideoElement | null>(null)
const loading = ref(true)
const buffering = ref(false)
const failed = ref(false)
const speed = ref(1)
const speeds = [0.5, 1, 1.5, 2]
const waiting = computed(() => !failed.value && (loading.value || buffering.value))

function ready() {
  loading.value = false
  buffering.value = false
  if (video.value) video.value.playbackRate = speed.value
}

watch(speed, (value) => {
  if (video.value && !failed.value) video.value.playbackRate = value
})

onBeforeUnmount(() => {
  const player = video.value
  if (!player) return
  player.pause()
  player.removeAttribute('src')
  player.load()
})
</script>

<template>
  <div class="overflow-hidden rounded-lg border border-line bg-raised">
    <video
      v-show="!failed"
      ref="video"
      :src="src"
      :aria-label="title"
      controls
      playsinline
      preload="metadata"
      class="block max-h-[40vh] min-h-32 w-full bg-black object-contain"
      @loadedmetadata="ready"
      @playing="buffering = false"
      @canplay="buffering = false"
      @pause="buffering = false"
      @waiting="buffering = !video?.paused"
      @error="failed = true"
    />
    <div v-if="failed" class="flex min-h-32 items-center justify-center gap-3 p-4 text-muted" role="alert">
      <Film :size="22" class="shrink-0" aria-hidden="true" />
      <p>{{ t.gallery.videoError }}</p>
    </div>
    <div class="flex flex-wrap items-center justify-between gap-2 border-t border-line px-3 py-2">
      <div class="flex flex-wrap items-center gap-2">
        <div v-if="!loading && !failed" role="group" :aria-label="t.gallery.playbackSpeed" class="flex items-center gap-0.5 rounded-md bg-surface p-0.5">
          <button
            v-for="rate in speeds"
            :key="rate"
            type="button"
            class="btn btn-ghost h-7 min-w-9 px-1.5 tabular-nums"
            :class="speed === rate ? '!bg-accent/15 !text-accent' : ''"
            :aria-pressed="speed === rate"
            @click="speed = rate"
          >{{ rate }}×</button>
        </div>
        <span v-if="waiting" role="status" class="flex items-center gap-1.5 text-muted">
          <LoaderCircle :size="14" class="motion-safe:animate-spin" aria-hidden="true" />{{ loading ? t.common.loading : t.gallery.buffering }}
        </span>
      </div>
      <button v-if="failed" type="button" class="btn" :title="t.gallery.openDefault" @click="emit('openExternal')"><ExternalLink :size="15" aria-hidden="true" />{{ t.gallery.openPlayer }}</button>
    </div>
  </div>
</template>
