<script setup lang="ts">
import { Copy } from '@lucide/vue'
import { ref } from 'vue'
import { t } from '../i18n'
import { useTasksStore } from '../stores/tasks'
import { copyOriginalScreenshot, type ScreenshotImage } from '../utils/screenshotImage'

const props = defineProps<{ item: ScreenshotImage }>()
const tasks = useTasksStore()
const busy = ref(false)

async function copy() {
  if (busy.value) return
  busy.value = true
  try {
    await tasks.guard(async () => {
      await copyOriginalScreenshot(props.item)
      tasks.toast(t.editor.originalCopied, 'ok')
    })
  } finally { busy.value = false }
}
</script>

<template>
  <button type="button" class="btn" :disabled="busy" @click="copy"><Copy :size="15" aria-hidden="true" />{{ t.editor.copyOriginal }}</button>
</template>
