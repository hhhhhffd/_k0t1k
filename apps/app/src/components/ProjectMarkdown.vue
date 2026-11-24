<script setup lang="ts">
import MarkdownIt from 'markdown-it'
import { computed } from 'vue'
import { useTasksStore } from '../stores/tasks'
import { openExternal } from '../utils/external'

const props = defineProps<{ source: string }>()
const tasks = useTasksStore()
const markdown = new MarkdownIt({ html: false, linkify: false })
markdown.validateLink = (url) => {
  try {
    const parsed = new URL(url)
    return parsed.protocol === 'https:' && !parsed.username && !parsed.password
  } catch {
    return false
  }
}
const rendered = computed(() => markdown.render(props.source))

function onClick(event: MouseEvent) {
  const link = (event.target as Element).closest('a')
  if (!link) return
  event.preventDefault()
  const url = link.getAttribute('href')
  if (url && markdown.validateLink(url)) void tasks.guard(() => openExternal(url))
}
</script>

<template>
  <div class="project-markdown break-words" @click="onClick" v-html="rendered" />
</template>

<style scoped>
.project-markdown :deep(p), .project-markdown :deep(ul), .project-markdown :deep(ol), .project-markdown :deep(pre), .project-markdown :deep(blockquote) { margin: 0.75em 0; }
.project-markdown :deep(h1), .project-markdown :deep(h2), .project-markdown :deep(h3), .project-markdown :deep(h4) { margin: 1em 0 0.4em; font-weight: 700; line-height: 1.3; }
.project-markdown :deep(h1) { font-size: 1.5em; }
.project-markdown :deep(h2) { font-size: 1.3em; }
.project-markdown :deep(h3) { font-size: 1.15em; }
.project-markdown :deep(ul) { list-style: disc; padding-left: 1.5em; }
.project-markdown :deep(ol) { list-style: decimal; padding-left: 1.5em; }
.project-markdown :deep(a) { color: var(--color-accent); text-decoration: underline; }
.project-markdown :deep(img) { max-width: 100%; height: auto; }
.project-markdown :deep(pre) { overflow-x: auto; padding: 0.75em; background: var(--color-raised); }
.project-markdown :deep(blockquote) { border-left: 3px solid currentColor; padding-left: 1em; }
.project-markdown :deep(table) { display: block; max-width: 100%; overflow-x: auto; }
.project-markdown :deep(th), .project-markdown :deep(td) { padding: 0.3em 0.6em; border: 1px solid var(--color-line); }
</style>
