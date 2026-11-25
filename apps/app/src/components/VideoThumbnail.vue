<script setup lang="ts">
import { Film, Play } from '@lucide/vue'
import { t } from '../i18n'
import { onBeforeUnmount, onMounted, ref } from 'vue'

defineProps<{ src: string }>()

const container = ref<HTMLElement | null>(null)
const video = ref<HTMLVideoElement | null>(null)
const visible = ref(false)
const ready = ref(false)
const failed = ref(false)
const duration = ref('')
function updateDuration() {
  const seconds = video.value?.duration
  if (seconds === undefined || !Number.isFinite(seconds) || seconds <= 0) return
  const total = Math.floor(seconds)
  const hours = Math.floor(total / 3600)
  const minutes = Math.floor(total / 60) % 60
  duration.value = `${hours ? `${hours}:${String(minutes).padStart(2, '0')}` : minutes}:${String(total % 60).padStart(2, '0')}`
}
let observer: IntersectionObserver | undefined

function releaseVideo() {
  const element = video.value
  if (!element) return
  element.pause()
  element.removeAttribute('src')
  element.load()
}

onMounted(() => {
  if (!container.value) return
  if (typeof IntersectionObserver === 'undefined') { visible.value = true; return }
  observer = new IntersectionObserver(([entry]) => {
    if (!entry) return
    if (!entry.isIntersecting) {
      releaseVideo()
      visible.value = false
      ready.value = false
    } else {
      visible.value = true
    }
  })
  observer.observe(container.value)
})

onBeforeUnmount(() => {
  observer?.disconnect()
  releaseVideo()
})
</script>

<template>
  <span ref="container" class="relative flex aspect-video items-center justify-center overflow-hidden bg-raised">
    <Film :size="32" class="text-faint" aria-hidden="true" />
    <video
      v-if="visible && !failed"
      ref="video"
      :src="src"
      muted
      playsinline
      preload="auto"
      aria-hidden="true"
      class="absolute inset-0 h-full w-full object-cover"
      :class="ready ? '' : 'invisible'"
      @loadedmetadata="updateDuration"
      @durationchange="updateDuration"
      @loadeddata="ready = true; video?.pause()"
      @play="video?.pause()"
      @error="failed = true"
    />
    <span class="sr-only">{{ t.gallery.videoType }}<template v-if="duration">, {{ duration }}</template></span>
    <span aria-hidden="true" class="absolute bottom-2 right-2 flex items-center gap-1 rounded bg-black/75 px-1.5 py-1 text-xs font-semibold text-white"><Play :size="12" fill="currentColor" />{{ duration }}</span>
  </span>
</template>
