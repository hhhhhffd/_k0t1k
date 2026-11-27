<script lang="ts">
import MarkdownIt from 'markdown-it'
import { defineComponent, h, type VNodeChild } from 'vue'

const markdown = new MarkdownIt({ html: false, linkify: false })
type Token = ReturnType<typeof markdown.parse>[number]
const tags: Record<string, string> = {
  paragraph_open: 'p', heading_open: 'h3', bullet_list_open: 'ul', ordered_list_open: 'ol',
  list_item_open: 'li', blockquote_open: 'blockquote', strong_open: 'strong', em_open: 'em',
  s_open: 's', link_open: 'span',
}

function nodes(tokens: Token[]): VNodeChild[] {
  let index = 0
  function group(): VNodeChild[] {
    const result: VNodeChild[] = []
    while (index < tokens.length) {
      const token = tokens[index++]!
      if (token.nesting === -1) break
      if (token.nesting === 1) {
        const children = group()
        const tag = tags[token.type]
        if (tag) result.push(h(tag, children)); else result.push(...children)
      } else if (token.type === 'inline') result.push(...nodes(token.children ?? []))
      else if (token.type === 'text' || token.type === 'html_inline' || token.type === 'html_block') result.push(token.content)
      else if (token.type === 'softbreak' || token.type === 'hardbreak') result.push(h('br'))
      else if (token.type === 'code_inline') result.push(h('code', token.content))
      else if (token.type === 'fence' || token.type === 'code_block') result.push(h('pre', h('code', token.content)))
      else if (token.type === 'image') result.push(token.content)
      else if (token.type === 'hr') result.push(h('hr'))
    }
    return result
  }
  return group()
}

export default defineComponent({
  props: { source: { type: String, required: true } },
  setup(props) { return () => h('div', { class: 'ai-answer selectable break-words' }, nodes(markdown.parse(props.source, {}))) },
})
</script>

<style scoped>
.ai-answer { font-size: 14px; line-height: 1.6; }
.ai-answer :deep(p), .ai-answer :deep(ul), .ai-answer :deep(ol), .ai-answer :deep(pre), .ai-answer :deep(blockquote) { margin: .6em 0; }
.ai-answer :deep(h3) { margin: 1em 0 .35em; font-size: 1.1em; font-weight: 700; }
.ai-answer :deep(ul) { list-style: disc; padding-left: 1.5em; }
.ai-answer :deep(ol) { list-style: decimal; padding-left: 1.5em; }
.ai-answer :deep(code) { font-family: monospace; }
.ai-answer :deep(pre) { overflow-x: auto; white-space: pre-wrap; overflow-wrap: anywhere; padding: .75em; border-radius: .4em; background: var(--c-base); }
.ai-answer :deep(blockquote) { border-left: 3px solid var(--c-line); padding-left: .75em; }
</style>
