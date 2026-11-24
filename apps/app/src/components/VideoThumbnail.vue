<script setup lang="ts">
import { Film } from '@lucide/vue'
import { onBeforeUnmount, onMounted, ref } from 'vue'

defineProps<{ src: string }>()

const container = ref<HTMLElement | null>(null)
const video = ref<HTMLVideoElement | null>(null)
const visible = ref(false)
const ready = ref(false)
const failed = ref(false)
let observer: IntersectionObserver | undefined

function releaseVideo() {
  const element = video.value
  if (!element) return
  element.pause()
  element.removeAttribute('src')
  element.load()
}

onMounted(() => {
  if (!container.value || typeof IntersectionObserver === 'undefined') return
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
      @loadeddata="ready = true; video?.pause()"
      @play="video?.pause()"
      @error="failed = true"
    />
  </span>
</template>
