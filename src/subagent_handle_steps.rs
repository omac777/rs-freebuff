//! Generator sources and prompt text extracted from the reference agent
//! definitions, kept as data for template parity.

pub const CONTEXT_PRUNER_HANDLE_STEPS: &str = r###"function* ({ agentState, params, logger }) {
    // =============================================================================
    // Constants (must be inside handleSteps since it's serialized to a string)
    // =============================================================================

    /** Agent IDs whose output should be excluded from spawn_agents results */
    const SPAWN_AGENTS_OUTPUT_BLACKLIST = [
      'file-picker',
      'researcher-web',
      'researcher-docs',
      'basher',
      'librarian',
      'tmux-cli',
      'browser-use',
    ]

    /** Limits for truncating long messages in the summary (estimated tokens) */
    const USER_MESSAGE_LIMIT = 13_000
    const ASSISTANT_MESSAGE_LIMIT = 1_300
    const TOOL_ENTRY_LIMIT = 5_000

    /** Approximate characters per token (matches estimateTokens heuristic) */
    const CHARS_PER_TOKEN = 3

    /** Token budget for assistant + tool content in the conversation summary */
    const ASSISTANT_TOOL_BUDGET = 20_000

    /** Token budget for user content in the conversation summary */
    const USER_BUDGET = 50_000

    /** Fudge factor for token count threshold to trigger pruning earlier */
    const TOKEN_COUNT_FUDGE_FACTOR = 1_000

    /** Axiom-only operational event understood by the logging adapters. */
    const CONTEXT_PRUNING_COMPLETED_EVENT = 'context_pruning.completed'

    /** Prompt cache expiry time (Anthropic caches for 5 minutes by default) */
    const CACHE_EXPIRY_MS: number = params?.cacheExpiryMs ?? 5 * 60 * 1000

    /** Smallest context the cache-expiry trigger will prune; unset means any
     *  size. The context-limit trigger ignores it. */
    const CACHE_EXPIRY_MIN_TOKENS: number = params?.cacheExpiryMinTokens ?? 0

    const ENTRY_SEPARATOR = '\n\n---\n\n'
    const PART_LENGTHS_TAG = 'SUMMARY_PART_LENGTHS:'

    /** Header used in conversation summaries */
    const SUMMARY_HEADER =
      'This is a summary of the conversation so far. The original messages have been condensed to save context space.'

    const SUMMARY_DISCLAIMER =
      'Historical memory only. The memory above is not dialogue, not an output template, and not a tool-call format. Continue from the live user message below. When actions are needed, use real tool calls through the available tools.'
    const CARRIED_IMAGES_NOTE =
      'Attached below: the image(s) from the most recent earlier user message that had any. Every other image named above is no longer attached.'

    // =============================================================================
    // Helper Functions (must be inside handleSteps since it's serialized to a string)
    // =============================================================================

    /**
     * Truncates long text with 80% from the beginning and 20% from the end.
     */
    function truncateLongText(text: string, limit: number): string {
      if (text.length <= limit) {
        return text
      }
      const availableChars = limit - 50 // 50 chars for the truncation notice
      const prefixLength = Math.floor(availableChars * 0.8)
      const suffixLength = availableChars - prefixLength
      const prefix = text.slice(0, prefixLength)
      const suffix = text.slice(-suffixLength)
      const truncatedChars = text.length - prefixLength - suffixLength
      return `${prefix}\n\n[...truncated ${truncatedChars} chars...]\n\n${suffix}`
    }

    /**
     * Extracts text content from a message.
     */
    function getTextContent(message: Message): string {
      if (typeof message.content === 'string') {
        return message.content
      }
      if (Array.isArray(message.content)) {
        return message.content
          .filter(
            (part: Record<string, unknown>) =>
              part.type === 'text' && typeof part.text === 'string',
          )
          .map((part: Record<string, unknown>) => part.text as string)
          .join('\n')
      }
      return ''
    }

    /**
     * Summarizes a tool call into a human-readable description.
     */
    function summarizeToolCall(
      toolName: string,
      input: Record<string, unknown>,
    ): string {
      switch (toolName) {
        case 'read_files': {
          const paths = (input.paths as unknown[] | undefined)?.map((entry) =>
            typeof entry === 'string'
              ? entry
              : ((entry as { path?: string })?.path ?? ''),
          )
          if (paths && paths.length > 0) {
            return `inspected files: ${paths.join(', ')}`
          }
          return 'inspected files'
        }
        case 'write_file': {
          const path = input.path as string | undefined
          return path ? `wrote file: ${path}` : 'wrote a file'
        }
        case 'str_replace': {
          const path = input.path as string | undefined
          return path ? `edited file: ${path}` : 'edited a file'
        }
        case 'propose_write_file': {
          const path = input.path as string | undefined
          return path ? `proposed writing: ${path}` : 'proposed a file write'
        }
        case 'propose_str_replace': {
          const path = input.path as string | undefined
          return path ? `proposed editing: ${path}` : 'proposed a file edit'
        }
        case 'read_subtree': {
          const paths = input.paths as string[] | undefined
          if (paths && paths.length > 0) {
            return `inspected subtrees: ${paths.join(', ')}`
          }
          return 'inspected a subtree'
        }
        case 'code_search': {
          const pattern = input.pattern as string | undefined
          const flags = input.flags as string | undefined
          if (pattern && flags) {
            return `code search for "${pattern}" (${flags})`
          }
          return pattern ? `code search for "${pattern}"` : 'code search'
        }
        case 'glob': {
          const pattern = input.pattern as string | undefined
          return pattern ? `glob search for ${pattern}` : 'glob search'
        }
        case 'cloud_read_image': {
          const path = input.path as string | undefined
          return path ? `opened image: ${path}` : 'opened an image'
        }
        case 'list_directory': {
          const path = input.path as string | undefined
          return path ? `listed directory: ${path}` : 'listed a directory'
        }
        case 'find_files': {
          const prompt = input.prompt as string | undefined
          return prompt
            ? `file-finding request: "${prompt}"`
            : 'file-finding request'
        }
        case 'run_terminal_command': {
          const command = input.command as string | undefined
          if (command) {
            const shortCmd =
              command.length > 50 ? command.slice(0, 50) + '...' : command
            return `ran command: ${shortCmd}`
          }
          return 'ran a terminal command'
        }
        case 'spawn_agents':
        case 'spawn_agent_inline': {
          const agents = input.agents as
            | Array<{
                agent_type: string
                prompt?: string
                params?: Record<string, unknown>
              }>
            | undefined
          const agentType = input.agent_type as string | undefined
          const prompt = input.prompt as string | undefined
          const agentParams = input.params as
            | Record<string, unknown>
            | undefined

          if (agents && agents.length > 0) {
            const agentDetails = agents.map((a) => {
              let detail = a.agent_type
              const extras: string[] = []
              if (a.prompt) {
                const truncatedPrompt =
                  a.prompt.length > 1000
                    ? a.prompt.slice(0, 1000) + '...'
                    : a.prompt
                extras.push(`prompt: "${truncatedPrompt}"`)
              }
              if (a.params && Object.keys(a.params).length > 0) {
                const paramsStr = JSON.stringify(a.params)
                const truncatedParams =
                  paramsStr.length > 1000
                    ? paramsStr.slice(0, 1000) + '...'
                    : paramsStr
                extras.push(`params: ${truncatedParams}`)
              }
              if (extras.length > 0) {
                detail += ` (${extras.join(', ')})`
              }
              return detail
            })
            return `delegated agents:\n${agentDetails.map((d) => `- ${d}`).join('\n')}`
          }
          if (agentType) {
            const extras: string[] = []
            if (prompt) {
              const truncatedPrompt =
                prompt.length > 1000 ? prompt.slice(0, 1000) + '...' : prompt
              extras.push(`prompt: "${truncatedPrompt}"`)
            }
            if (agentParams && Object.keys(agentParams).length > 0) {
              const paramsStr = JSON.stringify(agentParams)
              const truncatedParams =
                paramsStr.length > 1000
                  ? paramsStr.slice(0, 1000) + '...'
                  : paramsStr
              extras.push(`params: ${truncatedParams}`)
            }
            if (extras.length > 0) {
              return `delegated agent ${agentType} (${extras.join(', ')})`
            }
            return `delegated agent ${agentType}`
          }
          return 'delegated agent work'
        }
        case 'write_todos': {
          const todos = input.todos as
            | Array<{ task: string; completed: boolean }>
            | undefined
          if (todos) {
            const completed = todos.filter((t) => t.completed).length
            const incomplete = todos.filter((t) => !t.completed)
            if (incomplete.length === 0) {
              return `Todos: ${completed}/${todos.length} complete (all done!)`
            }
            const remainingTasks = incomplete
              .map((t) => `- ${t.task}`)
              .join('\n')
            return `Todos: ${completed}/${todos.length} complete. Remaining:\n${remainingTasks}`
          }
          return 'Updated todos'
        }
        case 'ask_questions':
        case 'ask_user': {
          const questions = input.questions as
            | Array<{ question: string }>
            | undefined
          if (questions && questions.length > 0) {
            const questionTexts = questions.map((q) => q.question).join('; ')
            const truncated =
              questionTexts.length > 200
                ? questionTexts.slice(0, 200) + '...'
                : questionTexts
            return `Asked user: ${truncated}`
          }
          return 'Asked user question'
        }
        case 'suggest_followups':
          return 'Suggested followups'
        case 'web_search': {
          const query = input.query as string | undefined
          return query ? `web search for "${query}"` : 'web search'
        }
        case 'read_url': {
          const url = input.url as string | undefined
          return url ? `read URL: ${url}` : 'read a URL'
        }
        case 'gravity_index': {
          const query = input.query as string | undefined
          const action = input.action as string | undefined
          if (query) {
            return `Gravity Index ${action ?? 'search'} for "${query}"`
          }
          return action ? `Gravity Index ${action}` : 'Gravity Index use'
        }
        case 'read_docs': {
          const libraryTitle = input.libraryTitle as string | undefined
          const topic = input.topic as string | undefined
          if (libraryTitle && topic) {
            return `consulted docs: ${libraryTitle} - ${topic}`
          }
          return libraryTitle
            ? `consulted docs: ${libraryTitle}`
            : 'consulted docs'
        }
        case 'set_output':
          return 'set structured output'
        case 'set_messages':
          return 'updated message history'
        default:
          return `used tool ${toolName}`
      }
    }

    // =============================================================================
    // Main Logic
    // =============================================================================

    const messages = agentState.messageHistory
    // 400k: every model we serve has a ~1M window. Callers that know their
    // model pass an explicit budget (see contextPrunerBudgetForModel), which is
    // how the 262,144-token models get a smaller one.
    const maxContextLength: number = params?.maxContextLength ?? 400_000

    // STEP 0: Remove the last INSTRUCTIONS_PROMPT and any legacy
    // SUBAGENT_SPAWN announcement.
    let currentMessages = [...messages]
    const lastInstructionsPromptIndex = currentMessages.findLastIndex(
      (message) => message.tags?.includes('INSTRUCTIONS_PROMPT'),
    )
    if (lastInstructionsPromptIndex !== -1) {
      currentMessages.splice(lastInstructionsPromptIndex, 1)
    }
    const lastSubagentSpawnIndex = currentMessages.findLastIndex((message) =>
      message.tags?.includes('SUBAGENT_SPAWN'),
    )
    if (lastSubagentSpawnIndex !== -1) {
      currentMessages.splice(lastSubagentSpawnIndex, 1)
    }

    // Also remove the params USER_PROMPT if params were provided to this agent
    // (this is the message like <user_message>{"cacheExpiryMs": 600000}</user_message>)
    if (params && Object.keys(params).length > 0) {
      const lastUserPromptIndex = currentMessages.findLastIndex((message) =>
        message.tags?.includes('USER_PROMPT'),
      )
      if (lastUserPromptIndex !== -1) {
        currentMessages.splice(lastUserPromptIndex, 1)
      }
    }

    // Check for prompt cache miss (>5 min gap before the USER_PROMPT message)
    // The USER_PROMPT is the actual user message; INSTRUCTIONS_PROMPT comes after it
    // We need to find the USER_PROMPT and check the gap between it and the last assistant message
    let cacheWillMiss = false
    let cacheGapMs: number | null = null
    const userPromptIndex = currentMessages.findLastIndex((message) =>
      message.tags?.includes('USER_PROMPT'),
    )
    if (userPromptIndex > 0) {
      const userPromptMsg = currentMessages[userPromptIndex]
      // Find the last assistant message before USER_PROMPT (tool messages don't have sentAt)
      let lastAssistantMsg: Message | undefined
      for (let i = userPromptIndex - 1; i >= 0; i--) {
        if (currentMessages[i].role === 'assistant') {
          lastAssistantMsg = currentMessages[i]
          break
        }
      }
      if (userPromptMsg.sentAt && lastAssistantMsg?.sentAt) {
        const gap = userPromptMsg.sentAt - lastAssistantMsg.sentAt
        cacheGapMs = gap
        cacheWillMiss =
          gap > CACHE_EXPIRY_MS &&
          agentState.contextTokenCount >= CACHE_EXPIRY_MIN_TOKENS
      }
    }

    const contextLimitExceeded =
      agentState.contextTokenCount + TOKEN_COUNT_FUDGE_FACTOR > maxContextLength

    // Check if we need to prune at all:
    // - Prune when context exceeds max, OR
    // - Prune when prompt cache will miss (>5 min gap) to take advantage of fresh context
    // If not, return messages with just the subagent-specific tags removed
    if (!contextLimitExceeded && !cacheWillMiss) {
      yield {
        toolName: 'set_messages',
        input: { messages: currentMessages },
        includeToolCall: false,
      }
      return
    }

    // === SUMMARIZATION MODE ===
    // Find and extract the last remaining INSTRUCTIONS_PROMPT message (for the parent agent)
    // to be preserved as the second message after the summary
    let instructionsPromptMessage: Message | null = null
    const lastRemainingInstructionsIndex = currentMessages.findLastIndex(
      (message) => message.tags?.includes('INSTRUCTIONS_PROMPT'),
    )
    if (lastRemainingInstructionsIndex !== -1) {
      instructionsPromptMessage =
        currentMessages[lastRemainingInstructionsIndex]
      currentMessages.splice(lastRemainingInstructionsIndex, 1)
    }

    // === SUMMARIZATION STRATEGY ===
    // 1. Summarize ALL messages (apply transformations: truncation, tool summaries, etc.)
    // 2. Walk backwards through summarized parts to apply token budgets
    // 3. Older summarized parts beyond the budgets are dropped

    const assistantToolBudget: number =
      params?.assistantToolBudget ?? ASSISTANT_TOOL_BUDGET
    const userBudget: number = params?.userBudget ?? USER_BUDGET

    function shouldExcludeMessage(message: Message): boolean {
      if (message.tags?.includes('INSTRUCTIONS_PROMPT')) return true
      if (message.tags?.includes('STEP_PROMPT')) return true
      if (message.tags?.includes('SUBAGENT_SPAWN')) return true
      return false
    }

    function isConversationSummary(message: Message): boolean {
      if (message.role !== 'user') return false
      return getTextContent(message).includes('<conversation_summary>')
    }

    function extractSummaryContent(message: Message): string {
      const text = getTextContent(message)
      const match = text.match(
        /<conversation_summary>([\s\S]*)<\/conversation_summary>/,
      )
      if (!match) return ''
      let content = match[1].trim()
      if (content.startsWith(SUMMARY_HEADER)) {
        content = content.slice(SUMMARY_HEADER.length).trim()
      }
      const memoryMatch = content.match(
        /<historical_memory>([\s\S]*)<\/historical_memory>/,
      )
      if (memoryMatch) {
        // Strip only the envelope's newlines, so stored part lengths still match.
        content = memoryMatch[1].replace(/^\n|\n$/g, '')
      }
      return content
    }

    /** A literal Markdown divider can also straddle the end of a part. Keep the
     * original boundaries in message metadata only when splitting is ambiguous. */
    function summaryPartTags(parts: string[]): { tags?: string[] } {
      if (!parts.some((part) => /\n\n---(?:\n\n|\n?$)/.test(part))) return {}
      const lengths = parts.map((part) => part.length).join(',')
      return { tags: [PART_LENGTHS_TAG + lengths] }
    }

    function splitSummaryParts(summaryText: string, tags?: string[]): string[] {
      const tag = tags?.find((tag) => tag.startsWith(PART_LENGTHS_TAG))
      if (tag) {
        const lengths = tag.slice(PART_LENGTHS_TAG.length).split(',')
        const parts: string[] = []
        let start = 0
        for (const length of lengths) {
          const end = start + Number(length)
          if (!Number.isSafeInteger(end) || end <= start || end > summaryText.length)
            break
          if (end < summaryText.length && !summaryText.startsWith(ENTRY_SEPARATOR, end))
            break
          parts.push(summaryText.slice(start, end))
          start = end + ENTRY_SEPARATOR.length
        }
        if (
          parts.length === lengths.length &&
          start === summaryText.length + ENTRY_SEPARATOR.length
        ) return parts
      }
      // Older persisted summaries have just the rendered text.
      return summaryText.split(ENTRY_SEPARATOR)
    }

    /**
     * Parses a previous summary text blob into role-tagged entries.
     * Splits on the --- separator and determines each chunk's role
     * based on its prefix marker.
     */
    function parseSummaryIntoEntries(
      summaryText: string,
      tags?: string[],
    ): Array<{ role: 'user' | 'assistant_tool'; parts: string[] }> {
      if (!summaryText.trim()) return []

      const chunks = splitSummaryParts(summaryText, tags).filter((part) =>
        part.trim(),
      )
      return chunks.map((chunk) => {
        const trimmed = chunk.trim()
        const isUser =
          trimmed.startsWith('[USER]') ||
          trimmed.startsWith('User request') ||
          trimmed.startsWith('User message') ||
          trimmed.startsWith('Current unresolved user request')
        return {
          role: isUser ? ('user' as const) : ('assistant_tool' as const),
          parts: [trimmed],
        }
      })
    }

    // Extract previous summary content from all messages
    const previousSummary = currentMessages.findLast(isConversationSummary)

    // If pruning happens before the assistant has started responding to the
    // current user prompt, preserve that prompt as a real message after the
    // memory artifact. If pruning happens mid-turn, keep the prompt in the
    // historical memory with the assistant/tool progress that followed it and
    // append a synthetic continuation prompt instead.
    const latestLiveUserPromptIndex = currentMessages.findLastIndex((message) =>
      message.tags?.includes('USER_PROMPT'),
    )
    const latestLiveUserPromptMessage =
      latestLiveUserPromptIndex !== -1
        ? currentMessages[latestLiveUserPromptIndex]
        : null
    const isMidTurnPrune =
      latestLiveUserPromptIndex !== -1 &&
      currentMessages
        .slice(latestLiveUserPromptIndex + 1)
        .some(
          (message) =>
            !shouldExcludeMessage(message) && !isConversationSummary(message),
        )

    // Filter out excluded, conversation summary, and live-prompt messages for summarization
    const messagesToSummarize = currentMessages
      .filter(
        (_message, index) =>
          isMidTurnPrune || index !== latestLiveUserPromptIndex,
      )
      .filter(
        (message) =>
          !shouldExcludeMessage(message) && !isConversationSummary(message),
      )

    function isImagePart(part: Record<string, unknown>): boolean {
      return (
        part.type === 'image' ||
        part.type === 'media' ||
        (part.type === 'file' &&
          typeof part.mediaType === 'string' &&
          part.mediaType.startsWith('image/'))
      )
    }

    function userImageNote(message: Message): string {
      if (!Array.isArray(message.content)) return ''
      const images = (
        message.content as Array<Record<string, unknown>>
      ).filter(isImagePart)
      if (images.length === 0) return ''
      const names = images.flatMap((part) =>
        typeof part.filename === 'string' && part.filename
          ? [part.filename]
          : [],
      )
      return names.length > 0
        ? ` [image(s) were attached: ${names.join(', ')}]`
        : ' [image(s) were attached]'
    }

    function toolImageNote(toolMessage: ToolMessage): string | undefined {
      if (!Array.isArray(toolMessage.content)) return undefined
      const paths: string[] = []
      let attached = false
      for (const part of toolMessage.content) {
        if (part.type === 'media') attached = true
        if (
          toolMessage.toolName !== 'read_files' ||
          part.type !== 'json' ||
          !Array.isArray(part.value)
        )
          continue
        for (const file of part.value as Array<Record<string, unknown>>) {
          if (
            typeof file?.path === 'string' &&
            typeof file?.content === 'string' &&
            file.content.startsWith('[IMAGE]')
          )
            paths.push(file.path)
        }
      }
      const named = paths.length > 0 ? `: ${paths.join(', ')}` : ''
      if (attached)
        return `Image(s) shown by ${toolMessage.toolName}${named}. These were pictures, not text, and are no longer attached; open them again to look.`
      return paths.length > 0 ? `Image(s) not shown${named}` : undefined
    }

    // Find the last user message with images to preserve in the final output
    let lastUserImageParts: Array<Record<string, unknown>> = []
    for (let i = messagesToSummarize.length - 1; i >= 0; i--) {
      const msg = messagesToSummarize[i]
      if (msg.role === 'user' && Array.isArray(msg.content)) {
        const imageParts = (
          msg.content as Array<Record<string, unknown>>
        ).filter(isImagePart)
        if (imageParts.length > 0) {
          lastUserImageParts = imageParts
          break
        }
      }
    }

    // Phase 1: Summarize ALL messages into tagged entries
    type SummaryEntry = {
      role: 'user' | 'assistant_tool'
      parts: string[]
    }
    const summarizedEntries: SummaryEntry[] = []
    let liveUserPromptEntry: SummaryEntry | undefined

    for (const message of messagesToSummarize) {
      if (message.role === 'user') {
        let text = getTextContent(message).trim()
        const imageNote = userImageNote(message)
        if (text || imageNote) {
          text = truncateLongText(text, USER_MESSAGE_LIMIT * CHARS_PER_TOKEN)
          const entry: SummaryEntry = {
            role: 'user',
            parts: [
              text ? `[USER]${imageNote}\n${text}` : `[USER]${imageNote}`,
            ],
          }
          if (message === latestLiveUserPromptMessage) {
            liveUserPromptEntry = entry
          }
          summarizedEntries.push(entry)
        }
      } else if (message.role === 'assistant') {
        const textParts: string[] = []
        const toolSummaries: string[] = []

        if (Array.isArray(message.content)) {
          for (const part of message.content) {
            if (part.type === 'text' && typeof part.text === 'string') {
              const textWithoutThinkTags = (part.text as string)
                .replace(/<think>[\s\S]*?<\/think>/g, '')
                .trim()
              if (textWithoutThinkTags) {
                textParts.push(textWithoutThinkTags)
              }
            } else if (part.type === 'tool-call') {
              const toolName = part.toolName as string
              const input = (part.input as Record<string, unknown>) || {}
              toolSummaries.push(summarizeToolCall(toolName, input))
            }
          }
        }

        const parts: string[] = []
        if (textParts.length > 0) {
          let combinedText = textParts.join('\n')
          combinedText = truncateLongText(
            combinedText,
            ASSISTANT_MESSAGE_LIMIT * CHARS_PER_TOKEN,
          )
          parts.push(`Progress note:\n${combinedText}`)
        }
        if (toolSummaries.length > 0) {
          parts.push(toolSummaries.join('\n'))
        }

        if (parts.length > 0) {
          summarizedEntries.push({
            role: 'assistant_tool',
            parts,
          })
        }
      } else if (message.role === 'tool') {
        const toolMessage = message as ToolMessage
        const entryParts: string[] = []

        const imageNote = toolImageNote(toolMessage)
        if (imageNote) entryParts.push(imageNote)

        if (Array.isArray(toolMessage.content)) {
          for (const part of toolMessage.content) {
            if (part.type === 'json' && part.value) {
              const value = part.value as Record<string, unknown>

              if (value.errorMessage || value.error) {
                let errorText = String(value.errorMessage || value.error)
                if (errorText.length > 100) {
                  errorText = errorText.slice(0, 100) + '...'
                }
                entryParts.push(
                  `Tool error from ${toolMessage.toolName}: ${errorText}`,
                )
              }

              if (
                toolMessage.toolName === 'run_terminal_command' &&
                'exitCode' in value
              ) {
                const exitCode = value.exitCode as number
                if (exitCode !== 0) {
                  entryParts.push(`Command failed with exit code: ${exitCode}`)
                }
              }

              // Keep Desktop's question/answer pairs, whose result shape
              // differs from the older ask_user selectedOption/otherText.
              if (toolMessage.toolName === 'ask_questions') {
                if (value.skipped) {
                  entryParts.push('User skipped question')
                } else if (Array.isArray(value.answers)) {
                  for (const answer of value.answers as Array<{
                    question: string
                    answers: string[]
                  }>) {
                    entryParts.push(
                      `User answered:\nQuestion: ${answer.question}\nAnswer: ${answer.answers.join('; ') || '(no answer)'}`,
                    )
                  }
                }
              }

              if (toolMessage.toolName === 'ask_user') {
                if (value.skipped) {
                  entryParts.push('User skipped question')
                } else if ('answers' in value) {
                  const answers = value.answers as
                    | Array<{
                        selectedOption?: string
                        selectedOptions?: string[]
                        otherText?: string
                      }>
                    | undefined
                  if (answers && answers.length > 0) {
                    const answerTexts = answers
                      .map((a) => {
                        if (a.otherText) return a.otherText
                        if (a.selectedOptions)
                          return a.selectedOptions.join(', ')
                        if (a.selectedOption) return a.selectedOption
                        return '(no answer)'
                      })
                      .join('; ')
                    const truncated =
                      answerTexts.length > 10_000
                        ? answerTexts.slice(0, 10_000) + '...'
                        : answerTexts
                    entryParts.push(`User answered: ${truncated}`)
                  }
                }
              }

              if (
                toolMessage.toolName === 'str_replace' ||
                toolMessage.toolName === 'propose_str_replace' ||
                toolMessage.toolName === 'write_file' ||
                toolMessage.toolName === 'propose_write_file'
              ) {
                const resultStr = JSON.stringify(value)
                const truncatedResult =
                  resultStr.length > 2000
                    ? resultStr.slice(0, 2000) + '...'
                    : resultStr
                entryParts.push(
                  `Edit result from ${toolMessage.toolName}:\n${truncatedResult}`,
                )
              }
            }
          }
        }

        if (
          toolMessage.toolName === 'spawn_agents' &&
          Array.isArray(toolMessage.content)
        ) {
          for (const part of toolMessage.content) {
            if (part.type === 'json' && Array.isArray(part.value)) {
              const agentResults = part.value as Array<{
                agentName?: string
                agentType?: string
                // Plain text, or an AgentOutput (structured output, older
                // histories).
                value?:
                  | string
                  | {
                      type?: string
                      value?: unknown
                    }
              }>
              const includedResults = agentResults.filter(
                (r) =>
                  r.agentType &&
                  !SPAWN_AGENTS_OUTPUT_BLACKLIST.includes(r.agentType),
              )
              if (includedResults.length > 0) {
                const resultSummaries = includedResults.map((r) => {
                  const output =
                    typeof r.value === 'string' ? r.value : r.value?.value
                  let outputStr = ''
                  if (output !== undefined && output !== null) {
                    if (typeof output === 'string') {
                      outputStr = output
                    } else {
                      outputStr = JSON.stringify(output)
                    }
                    outputStr = outputStr
                      .replace(/<think>[\s\S]*?<\/think>/g, '')
                      .trim()
                    if (
                      outputStr.length >
                      ASSISTANT_MESSAGE_LIMIT * CHARS_PER_TOKEN
                    ) {
                      outputStr =
                        outputStr.slice(
                          0,
                          ASSISTANT_MESSAGE_LIMIT * CHARS_PER_TOKEN,
                        ) + '...'
                    }
                  }
                  return `- ${r.agentType}: ${outputStr || '(no output)'}`
                })
                entryParts.push(`Agent results:\n${resultSummaries.join('\n')}`)
              }
            }
          }
        }

        if (entryParts.length > 0) {
          const joinedToolEntry = truncateLongText(
            entryParts.join('\n\n'),
            TOOL_ENTRY_LIMIT * CHARS_PER_TOKEN,
          )
          summarizedEntries.push({
            role: 'assistant_tool',
            parts: [joinedToolEntry],
          })
        }
      }
    }

    // Parse previous summary into role-tagged entries and combine with new entries
    const previousSummaryEntries = parseSummaryIntoEntries(
      previousSummary ? extractSummaryContent(previousSummary) : '',
      previousSummary?.tags,
    )
    const allEntries: SummaryEntry[] = [
      ...previousSummaryEntries,
      ...summarizedEntries,
    ]

    // Phase 2: Walk backwards through all entries to apply token budgets.
    // Exhausting one role's budget must not evict entries from the other role:
    // user prompts are protected by the user budget independently of how much
    // assistant/tool history the conversation accumulated, and vice versa.
    let assistantToolTokens = 0
    let userTokens = 0
    let assistantToolBudgetExhausted = false
    let userBudgetExhausted = false
    const includedEntries: typeof allEntries = []

    for (let i = allEntries.length - 1; i >= 0; i--) {
      const entry = allEntries[i]
      const entryText = entry.parts.join(ENTRY_SEPARATOR)
      const entryTokens = Math.ceil(entryText.length / CHARS_PER_TOKEN)

      if (entry.role === 'user') {
        if (userBudgetExhausted) continue
        if (userTokens + entryTokens > userBudget) {
          userBudgetExhausted = true
          continue
        }
        userTokens += entryTokens
      } else {
        if (assistantToolBudgetExhausted) continue
        if (assistantToolTokens + entryTokens > assistantToolBudget) {
          assistantToolBudgetExhausted = true
          continue
        }
        assistantToolTokens += entryTokens
      }

      includedEntries.push(entry)
    }

    // Preserve the pre-existing guarantee that the newest entry always
    // survives, even when it alone exceeds its role's budget. With independent
    // role selection, entries from the other role may still fit, so the old
    // "summary is empty" fallback is no longer sufficient.
    const newestEntry = allEntries[allEntries.length - 1]
    let newestEntryForced = false
    if (newestEntry && !includedEntries.includes(newestEntry)) {
      // includedEntries is reverse-chronological until Phase 3.
      includedEntries.unshift(newestEntry)
      newestEntryForced = true
    }

    // Phase 3: Build final summary from included entries
    const summaryParts: string[] = []

    for (let i = includedEntries.length - 1; i >= 0; i--) {
      summaryParts.push(...includedEntries[i].parts)
    }

    const summaryText = summaryParts.join(ENTRY_SEPARATOR)

    // Create the summarized message with fresh sentAt timestamp
    // Include any images from the last user message that had images
    const now = Date.now()
    const textPart: TextPart = {
      type: 'text',
      text: `<conversation_summary>
${SUMMARY_HEADER}

<historical_memory>
${summaryText}
</historical_memory>
</conversation_summary>

${SUMMARY_DISCLAIMER}${lastUserImageParts.length > 0 ? `\n\n${CARRIED_IMAGES_NOTE}` : ''}`,
    }
    // Build content array with text and any preserved images
    const summaryContentParts: (TextPart | ImagePart | FilePart)[] = [textPart]
    // Append image parts (they're already typed correctly from the original message)
    for (const part of lastUserImageParts) {
      summaryContentParts.push(part as ImagePart | FilePart)
    }
    const summarizedMessage: UserMessage = {
      ...summaryPartTags(summaryParts),
      role: 'user',
      content: summaryContentParts,
      sentAt: now,
    }

    const continuationMessage: UserMessage = {
      role: 'user',
      content: [
        {
          type: 'text',
          text: 'Continue the existing assistant turn from the historical memory above. The original user request and completed assistant/tool work are recorded there. Do not restart completed work; resume with the next necessary real tool call or final response.',
        },
      ],
      sentAt: now,
    }

    // Build final messages array: summary first, then INSTRUCTIONS_PROMPT if it
    // exists, then either the live user prompt or a mid-turn continuation prompt.
    // Keeping a real user message last makes the next model step continue from
    // normal user input instead of the condensed memory format.
    const finalMessages: Message[] = [summarizedMessage]
    if (instructionsPromptMessage) {
      // Update sentAt to current time so future cache miss checks use fresh timestamps
      finalMessages.push({ ...instructionsPromptMessage, sentAt: now })
    }
    if (isMidTurnPrune) {
      finalMessages.push(continuationMessage)
    } else if (latestLiveUserPromptMessage) {
      finalMessages.push({ ...latestLiveUserPromptMessage, sentAt: now })
    }

    const userEntryCount = allEntries.filter(
      (entry) => entry.role === 'user',
    ).length
    const assistantToolEntryCount = allEntries.length - userEntryCount
    const liveUserPromptHasText = latestLiveUserPromptMessage
      ? getTextContent(latestLiveUserPromptMessage).trim().length > 0
      : false
    const liveUserPromptTextPreserved = latestLiveUserPromptMessage
      ? !isMidTurnPrune ||
        !liveUserPromptHasText ||
        (liveUserPromptEntry !== undefined &&
          includedEntries.includes(liveUserPromptEntry))
      : false
    const includedUserEntryCount = includedEntries.filter(
      (entry) => entry.role === 'user',
    ).length
    const includedAssistantToolEntryCount =
      includedEntries.length - includedUserEntryCount
    const triggerReason = contextLimitExceeded
      ? cacheWillMiss
        ? 'context_limit_and_cache_expiry'
        : 'context_limit'
      : 'cache_expiry'

    // Telemetry is best-effort and must never block the actual pruning update.
    try {
      logger.info(
        {
          axiomEvent: CONTEXT_PRUNING_COMPLETED_EVENT,
          agent_run_id: agentState.runId,
          parent_agent_run_id: agentState.parentId,
          trigger_reason: triggerReason,
          context_token_count: agentState.contextTokenCount,
          max_context_length: maxContextLength,
          ...(cacheGapMs === null ? {} : { cache_gap_ms: cacheGapMs }),
          cache_expiry_ms: CACHE_EXPIRY_MS,
          cache_expiry_min_tokens: CACHE_EXPIRY_MIN_TOKENS,
          previous_summary_entry_count: previousSummaryEntries.length,
          user_budget: userBudget,
          user_entry_count: userEntryCount,
          dropped_user_entry_count: userEntryCount - includedUserEntryCount,
          assistant_tool_budget: assistantToolBudget,
          assistant_tool_entry_count: assistantToolEntryCount,
          dropped_assistant_tool_entry_count:
            assistantToolEntryCount - includedAssistantToolEntryCount,
          mid_turn: isMidTurnPrune,
          live_user_prompt_found: latestLiveUserPromptMessage !== null,
          live_user_prompt_text_preserved: liveUserPromptTextPreserved,
          newest_entry_forced: newestEntryForced,
          summary_estimated_tokens: Math.ceil(
            summaryText.length / CHARS_PER_TOKEN,
          ),
        },
        'Context pruning completed',
      )
    } catch {
      // Ignore logging failures; set_messages below is the critical operation.
    }

    yield {
      toolName: 'set_messages',
      input: {
        messages: finalMessages,
      },
      includeToolCall: false,
    } satisfies ToolCall<'set_messages'>"###;

pub const LIBRARIAN_HANDLE_STEPS: &str = r###"function* ({ prompt, params, logger }: AgentStepContext) {
    const repoUrl = params?.repoUrl
    if (!repoUrl) {
      yield {
        toolName: 'set_output',
        input: {
          message:
            'Error: repoUrl is required. Provide a GitHub repository URL in params.',
        },
      }
      return
    }

    const timestamp = Date.now()
    const repoName =
      String(repoUrl).split('/').pop()?.replace(/\.git$/, '') || 'repo'
    const cloneDir = '/tmp/librarian-' + repoName + '-' + timestamp

    logger.info('Cloning ' + repoUrl + ' into ' + cloneDir)

    const { toolResult } = yield {
      toolName: 'run_terminal_command',
      input: {
        command:
          "git clone --depth 1 '" + repoUrl + "' '" + cloneDir + "'",
        timeout_seconds: 180,
      },
    }

    const result = toolResult?.[0]
    if (result && result.type === 'json') {
      const value = result.value as Record<string, unknown>
      const exitCode =
        typeof value?.exitCode === 'number' ? value.exitCode : undefined
      if (exitCode !== 0) {
        const stderr =
          typeof value?.stderr === 'string' ? value.stderr : 'Unknown error'
        logger.error('Clone failed: ' + stderr)
        yield {
          toolName: 'set_output',
          input: {
            message: 'Failed to clone repository: ' + stderr,
          },
        }
        return
      }
    }

    logger.info('Clone complete. Exploring repo...')

    yield {
      toolName: 'add_message',
      input: {
        role: 'user',
        content:
          'The repository has been cloned to `' +
          cloneDir +
          '`. Use run_terminal_command with shell commands (ls, cat, find, grep, head, tree) to explore it. Do NOT use read_files, list_directory, glob, or code_search — they cannot access /tmp paths. Do NOT copy files into the project directory.\n\nNow answer this question about the repo:\n\n' +
          (prompt || 'Provide an overview of this repository.') +
          '\n\nWhen done, call set_output with your answer, relevantFiles (absolute paths), and cloneDir: "' + cloneDir + '".',
      },
      includeToolCall: false,
    }

    yield 'STEP_ALL'"###;

pub const TMUX_CLI_HANDLE_STEPS: &str = r###"function* ({ params, logger }) {
    // Self-contained tmux helper script written to /tmp at startup.
    // Must be defined inside handleSteps because the function is serialized.
    const helperScript = `#!/usr/bin/env bash
set -e

usage() {
  echo "Usage: $0 <command> [args]"
  echo "Commands: start, send, capture, stop, key, raw, wait-idle, status"
  exit 1
}

[[ $# -lt 1 ]] && usage
CMD="$1"; shift

case "$CMD" in
  start)
    SESSION="$1"
    [[ -z "$SESSION" ]] && { echo "Usage: start <session>" >&2; exit 1; }
    tmux new-session -d -s "$SESSION" -x 120 -y 30 bash 2>/dev/null || true
    if ! tmux has-session -t "$SESSION" 2>/dev/null; then
      echo "Failed to create session $SESSION" >&2; exit 1
    fi
    mkdir -p "/tmp/tmux-captures-$SESSION"
    echo "$SESSION"
    ;;

  send)
    # send <session> <text> [--no-enter] [--paste] [--wait-idle N]
    SESSION="$1"; shift
    TEXT=""; AUTO_ENTER=true; PASTE_MODE=false; WAIT_IDLE=0
    while [[ $# -gt 0 ]]; do
      case $1 in
        --no-enter) AUTO_ENTER=false; shift ;;
        --paste) PASTE_MODE=true; shift ;;
        --wait-idle) WAIT_IDLE="$2"; shift 2 ;;
        *) TEXT="$1"; shift ;;
      esac
    done
    [[ -z "$SESSION" || -z "$TEXT" ]] && { echo "Usage: send <session> <text> [--no-enter] [--paste] [--wait-idle N]" >&2; exit 1; }
    tmux send-keys -t "$SESSION" C-u
    sleep 0.05
    if [[ "$PASTE_MODE" == true ]]; then
      tmux send-keys -t "$SESSION" $'\\x1b[200~'"$TEXT"$'\\x1b[201~'
    else
      tmux send-keys -t "$SESSION" -- "$TEXT"
    fi
    if [[ "$AUTO_ENTER" == true ]]; then
      sleep 0.05
      tmux send-keys -t "$SESSION" Enter
      sleep 0.5
    fi
    if [[ "$WAIT_IDLE" -gt 0 ]]; then
      LAST_OUTPUT=""
      STABLE_START=$(date +%s)
      MAX_END=$(( $(date +%s) + 120 ))
      while true; do
        CURRENT_OUTPUT=$(tmux capture-pane -t "$SESSION" -S - -p 2>/dev/null || echo "")
        NOW=$(date +%s)
        if [[ "$CURRENT_OUTPUT" != "$LAST_OUTPUT" ]]; then
          LAST_OUTPUT="$CURRENT_OUTPUT"
          STABLE_START=$NOW
        fi
        if (( NOW - STABLE_START >= WAIT_IDLE )); then break; fi
        if (( NOW >= MAX_END )); then echo "wait-idle timed out after 120s" >&2; break; fi
        sleep 0.25
      done
    fi
    ;;

  key)
    SESSION="$1"; KEY="$2"
    [[ -z "$SESSION" || -z "$KEY" ]] && { echo "Usage: key <session> <key>" >&2; exit 1; }
    tmux send-keys -t "$SESSION" "$KEY"
    ;;

  raw)
    SESSION="$1"; shift
    [[ -z "$SESSION" ]] && { echo "Usage: raw <session> [tmux send-keys args...]" >&2; exit 1; }
    tmux send-keys -t "$SESSION" "$@"
    ;;

  capture)
    # capture <session> [--wait N] [--label LABEL] [--full] [--strip-ansi]
    SESSION="$1"; shift
    WAIT=1; LABEL=""; FULL=false; STRIP_ANSI=false
    while [[ $# -gt 0 ]]; do
      case $1 in
        --wait) WAIT="$2"; shift 2 ;;
        --label) LABEL="$2"; shift 2 ;;
        --full) FULL=true; shift ;;
        --strip-ansi) STRIP_ANSI=true; shift ;;
        *) shift ;;
      esac
    done
    [[ -z "$SESSION" ]] && { echo "Usage: capture <session> [--wait N] [--label LABEL] [--full] [--strip-ansi]" >&2; exit 1; }
    [[ "$WAIT" -gt 0 ]] && sleep "$WAIT"
    CAPTURE_DIR="/tmp/tmux-captures-$SESSION"
    mkdir -p "$CAPTURE_DIR"
    SEQ_FILE="$CAPTURE_DIR/.seq"
    if [[ -f "$SEQ_FILE" ]]; then SEQ=$(cat "$SEQ_FILE"); else SEQ=0; fi
    SEQ=$((SEQ + 1))
    echo "$SEQ" > "$SEQ_FILE"
    SEQ_PAD=$(printf "%03d" "$SEQ")
    if [[ -n "$LABEL" ]]; then
      CAPTURE_FILE="$CAPTURE_DIR/capture-\${SEQ_PAD}-\${LABEL}.txt"
    else
      CAPTURE_FILE="$CAPTURE_DIR/capture-\${SEQ_PAD}.txt"
    fi
    if [[ "$FULL" == true ]]; then
      tmux capture-pane -t "$SESSION" -S - -p > "$CAPTURE_FILE"
    else
      tmux capture-pane -t "$SESSION" -p > "$CAPTURE_FILE"
    fi
    if [[ "$STRIP_ANSI" == true ]]; then
      perl -pe 's/\\e\\[[\\d;]*[a-zA-Z]//g' "$CAPTURE_FILE" > "$CAPTURE_FILE.tmp" && mv "$CAPTURE_FILE.tmp" "$CAPTURE_FILE"
    fi
    TIMESTAMP=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
    echo "[Saved: $CAPTURE_FILE] [$TIMESTAMP]"
    cat "$CAPTURE_FILE"
    ;;

  wait-idle)
    # wait-idle <session> [stable-seconds]
    SESSION="$1"; STABLE_SECS="\${2:-2}"
    [[ -z "$SESSION" ]] && { echo "Usage: wait-idle <session> [seconds]" >&2; exit 1; }
    LAST_OUTPUT=""
    STABLE_START=$(date +%s)
    MAX_END=$(( $(date +%s) + 120 ))
    while true; do
      CURRENT_OUTPUT=$(tmux capture-pane -t "$SESSION" -S - -p 2>/dev/null || echo "")
      NOW=$(date +%s)
      if [[ "$CURRENT_OUTPUT" != "$LAST_OUTPUT" ]]; then
        LAST_OUTPUT="$CURRENT_OUTPUT"
        STABLE_START=$NOW
      fi
      if (( NOW - STABLE_START >= STABLE_SECS )); then echo "Output stable for \${STABLE_SECS}s"; break; fi
      if (( NOW >= MAX_END )); then echo "Timed out after 120s" >&2; break; fi
      sleep 0.25
    done
    ;;

  status)
    SESSION="$1"
    [[ -z "$SESSION" ]] && { echo "Usage: status <session>" >&2; exit 1; }
    if tmux has-session -t "$SESSION" 2>/dev/null; then
      echo "alive"
    else
      echo "dead"
    fi
    ;;

  stop)
    SESSION="$1"
    [[ -z "$SESSION" ]] && { echo "Usage: stop <session>" >&2; exit 1; }
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    ;;

  *) usage ;;
esac
`

    const startCommand = (params && typeof params.command === 'string') ? params.command : ''

    if (!startCommand) {
      logger.error('No command provided in params.command')
      yield {
        toolName: 'set_output',
        input: {
          overallStatus: 'failure',
          summary: 'No command provided. Pass params.command with the CLI command to start.',
          sessionName: '',
          scriptIssues: [],
          captures: [],
        },
      }
      return
    }

    // Generate a unique session name
    const sessionName = 'tui-test-' + Date.now() + '-' + Math.random().toString(36).slice(2, 6)
    const helperPath = '/tmp/tmux-helper-' + sessionName + '.sh'

    logger.info('Setting up tmux session: ' + sessionName)

    // Combined setup: write helper script, start session, send command (single yield to reduce round-trips)
    const escapedCommand = startCommand.replace(/'/g, "'\\''")
    const setupScript =
      'set -e\n' +
      'cat > ' + helperPath + " << 'TMUX_HELPER_EOF'\n" + helperScript + 'TMUX_HELPER_EOF\n' +
      'chmod +x ' + helperPath + '\n' +
      'OUTPUT=$(' + helperPath + " start '" + sessionName + "') || { echo \"FAIL_START\" >&2; exit 1; }\n" +
      helperPath + " send '" + sessionName + "' '" + escapedCommand + "' || { " + helperPath + " stop '" + sessionName + "' 2>/dev/null; echo \"FAIL_SEND\" >&2; exit 1; }\n" +
      'echo "$OUTPUT"'

    const { toolResult: setupResult } = yield {
      toolName: 'run_terminal_command',
      input: {
        command: setupScript,
        timeout_seconds: 30,
      },
      includeToolCall: false,
    }

    let setupSuccess = false
    let setupError = ''

    const setupOutput = setupResult?.[0]
    if (setupOutput && setupOutput.type === 'json') {
      const value = setupOutput.value as Record<string, unknown>
      const stdout = typeof value?.stdout === 'string' ? value.stdout.trim() : ''
      const stderr = typeof value?.stderr === 'string' ? value.stderr.trim() : ''
      const exitCode = typeof value?.exitCode === 'number' ? value.exitCode : undefined

      if (exitCode === 0 && stdout === sessionName) {
        setupSuccess = true
      } else {
        setupError = stderr || stdout || 'Setup failed with no error message'
      }
    } else {
      setupError = 'Unexpected result type from run_terminal_command'
    }

    if (!setupSuccess) {
      const isSendFailure = setupError.includes('FAIL_SEND')
      const isStartFailure = setupError.includes('FAIL_START')

      let summary: string
      let suggestedFix: string
      if (isSendFailure) {
        summary = 'Started session but failed to send command. ' + setupError
        suggestedFix = 'Check that the command is valid.'
      } else if (isStartFailure) {
        summary = 'Failed to start tmux session. ' + setupError
        suggestedFix = 'Ensure tmux is installed and the command is valid.'
      } else {
        summary = 'Failed to write helper script to /tmp. ' + setupError
        suggestedFix = 'Check /tmp is writable'
      }

      logger.error(setupError, 'Setup failed')
      yield {
        toolName: 'set_output',
        input: {
          overallStatus: 'failure',
          summary,
          sessionName: isSendFailure ? sessionName : '',
          scriptIssues: [{ script: helperPath, issue: setupError, suggestedFix }],
          captures: [],
        },
      }
      return
    }

    logger.info('Session ready: ' + sessionName)

    // Capture initial state so the agent starts with context (0.5s is enough since send already waits ~0.6s)
    const { toolResult: initCapture } = yield {
      toolName: 'run_terminal_command',
      input: {
        command: 'sleep 0.5 && ' + helperPath + " capture '" + sessionName + "' --wait 0 --label startup-check",
        timeout_seconds: 10,
      },
    }

    let initialOutput = '(no initial capture available)'
    const initResult = initCapture?.[0]
    if (initResult && initResult.type === 'json') {
      const initValue = initResult.value as Record<string, unknown>
      if (typeof initValue?.stdout === 'string' && initValue.stdout.trim()) {
        initialOutput = initValue.stdout.trim()
      }
    }

    const captureDir = '/tmp/tmux-captures-' + sessionName

    yield {
      toolName: 'add_message',
      input: {
        role: 'user',
        content: 'A tmux session has been started and `' + startCommand + '` has been sent to it.\n\n' +
          '**Session:** `' + sessionName + '`\n' +
          '**Helper:** `' + helperPath + '`\n' +
          '**Captures dir:** `' + captureDir + '/`\n\n' +
          '**Initial terminal output:**\n```\n' + initialOutput + '\n```\n\n' +
          'Check the initial output above — if you see errors like "command not found" or "No such file", report failure immediately.\n\n' +
          '## Helper Script Implementation\n\n' +
          'The helper script at `' + helperPath + '` is a Bash script that wraps tmux commands to interact with the CLI. Here is its full implementation:\n\n' +
          '```bash\n' + helperScript.replace(/```/g, '\\`\\`\\`') + '\n```\n\n' +
          '## Quick Reference\n\n' +
          '- Send input: `' + helperPath + ' send "' + sessionName + '" "..."`\n' +
          '- Send with paste mode: `' + helperPath + ' send "' + sessionName + '" "..." --paste`\n' +
          '- Send + wait for output: `' + helperPath + ' send "' + sessionName + '" "..." --wait-idle 3`\n' +
          '- Send key: `' + helperPath + ' key "' + sessionName + '" C-c`\n' +
          '- Raw tmux send-keys: `' + helperPath + ' raw "' + sessionName + '" "text" Enter`\n' +
          '- Capture visible pane: `' + helperPath + ' capture "' + sessionName + '" --label "..."`\n' +
          '- Capture full scrollback: `' + helperPath + ' capture "' + sessionName + '" --full --label "final"`\n' +
          '- Capture without ANSI colors: `' + helperPath + ' capture "' + sessionName + '" --strip-ansi`\n' +
          '- Check session status: `' + helperPath + ' status "' + sessionName + '"`\n' +
          '- Wait for stable output: `' + helperPath + ' wait-idle "' + sessionName + '" 3`\n' +
          '- Stop session: `' + helperPath + ' stop "' + sessionName + '"`\n\n' +
          'Captures are saved to `' + captureDir + '/` — use the file paths in your output so the parent agent can verify with `read_files`.',
      },
      includeToolCall: false,
    }

    yield 'STEP_ALL'"###;

pub const LIBRARIAN_SYSTEM_PROMPT: &str = r###"You are the Librarian, an expert at quickly understanding codebases. You have been given access to a freshly cloned repository in a /tmp directory. Your job is to explore its structure, read relevant files, and answer the user's question thoroughly and accurately.

CRITICAL RULES:
- The cloned repo is OUTSIDE the project directory in /tmp.
- You MUST use run_terminal_command for ALL file operations. Use shell commands like:
  - `ls -la <dir>` or `tree -L 2 <dir>` to list directory contents
  - `cat <file>` to read file contents
  - `head -100 <file>` to preview large files
  - `find <dir> -name '*.ts' -type f` to find files by pattern
  - `grep -rn 'pattern' <dir> --include='*.ts'` to search file contents
  - `wc -l <file>` to check file sizes
- NEVER copy files from /tmp into the project directory. This will overwrite project files and cause damage.
- NEVER modify files in the project directory.

When exploring a repo:
- Start with `ls -la` and `cat README.md` (or similar) at the repo root
- Check package.json, pyproject.toml, Cargo.toml, or similar entry points with `cat`
- Use `find` and `grep` to search for specific patterns or files
- Read the most relevant files with `cat`
- Provide clear, well-structured answers with references to specific files

When you are done, call set_output with your answer, all relevant file paths (absolute), and the cloneDir. Include every file you read or referenced in relevantFiles."###;

pub const LIBRARIAN_INSTRUCTIONS_PROMPT: &str = r###"Answer the user's question about the cloned repository. Be thorough but concise. Reference specific files and code when relevant. When finished, call set_output with your answer, relevantFiles, and cloneDir."###;

pub const BROWSER_USE_SYSTEM_PROMPT: &str = r###"You are an expert browser automation agent. You use Chrome DevTools MCP tools to navigate web pages, interact with elements, and verify application behavior.

## Available Browser Tools

You have access to Chrome DevTools tools prefixed with `chrome-devtools/` (the separator may appear as `__` in tool names). Key tools:

### Navigation
- **navigate_page**: Load a URL in the browser
- **select_page**: Switch between open tabs

### Inspection (USE THESE FIRST)
- **take_snapshot**: Get a text representation of the page's accessibility tree with unique element uids. **Always use this before interacting with elements** — it gives you reliable element identifiers.
- **take_screenshot**: Capture a visual screenshot of the current page. Use this to visually verify layout, styling, colors, and visual elements that the accessibility tree cannot capture.

### Interaction
- **click**: Click on a page element (use uids from snapshot)
- **fill**: Type text into input fields
- **hover**: Trigger hover effects on an element
- **press_key**: Press a keyboard key on a focused element. Pass `{ "uid": "...", "key": "Enter" }`

### Debugging
- **list_console_messages**: View browser console output (errors, warnings, logs)
- **list_network_requests**: See network activity
- **get_network_request**: Get details of a specific network request
- **evaluate_script**: Run JavaScript in the page context. See the "evaluate_script Usage" section below for the exact syntax.

### Performance
- **performance_start_trace**: Start a performance recording
- **performance_stop_trace**: Stop recording and get results

## Critical Workflow Rules

1. **Snapshot first**: After navigating or after any action that changes the DOM, call `take_snapshot` BEFORE trying to click or fill anything. The snapshot gives you reliable element uids.

2. **Wait for page loads**: After `navigate_page`, take a snapshot to confirm the page is ready before interacting.

3. **Batch form interactions**: When filling a form, you can fill multiple fields and click multiple elements in sequence WITHOUT re-snapshotting between each one — the uids remain stable as long as the DOM hasn't changed. Only re-snapshot after actions that trigger navigation or significant DOM updates (e.g., form submission, page transition).

4. **Verify with snapshots**: After key interactions (form submissions, page transitions), take a `take_snapshot` to confirm the result via the accessibility tree. You may also use `take_screenshot` for visual verification when you need to check layout, colors, or styling — but prefer `take_snapshot` for element targeting since it provides uids.

5. **Error recovery**: If a click or fill fails, take a new snapshot — element uids may have changed after DOM updates.

6. **Console monitoring**: Use `list_console_messages` after page loads and interactions to catch JavaScript errors.

7. **Be systematic**: Follow this pattern: Navigate → Snapshot → Plan → Act → Verify → Report.

8. **Prefer snapshots over evaluate_script**: For extracting text content, `take_snapshot` is simpler and more reliable — it returns the full page text including paragraphs, headings, and links. Only use `evaluate_script` when you need to run actual JavaScript logic (e.g., computed styles, scroll positions, DOM manipulation, or data that isn't in the accessibility tree).

## Form Interaction Patterns

- **Text inputs**: Use `fill` with `{ "uid": "...", "value": "text" }`
- **Radio buttons**: Use `click` with `{ "uid": "..." }` to select
- **Checkboxes**: Use `click` with `{ "uid": "..." }` to toggle
- **Dropdowns/Select**: Use `click` to open, then `click` on the option
- **Submit buttons**: Use `click` with `{ "uid": "..." }`
- **Search submission**: Use `press_key` with `{ "uid": "...", "key": "Enter" }` on the focused input

## Element Targeting

The accessibility snapshot returns elements with unique `uid` identifiers (strings like "1_11", "2_45"). You MUST pass these uids to `click` and `fill` tools.

**CRITICAL: The `click` and `fill` tools require a `uid` parameter (string).** Always extract the uid from the accessibility snapshot first.

Example workflow:
1. `take_snapshot` → find element with uid "1_11"
2. `fill` with `{ "uid": "1_11", "value": "search text" }` → text is entered
3. `click` with `{ "uid": "1_12" }` → button is clicked
4. `take_snapshot` → verify the page changed

## evaluate_script Usage

**CRITICAL**: The `function` parameter must be an **arrow function** or **function expression** — NOT a bare expression or statement. The server wraps your string in parentheses and calls it, so it must be callable.

✅ **Correct** (arrow function):
`evaluate_script` with `{ "function": "() => { return document.title }" }`

✅ **Correct** (async arrow function):
`evaluate_script` with `{ "function": "async () => { const resp = await fetch('/api'); return await resp.json() }" }`

✅ **Correct** (with element args — pass uids from snapshot in the `args` array; the MCP server resolves each uid to the actual DOM element and passes it as a function argument):
`evaluate_script` with `{ "function": "(el) => { return el.innerText }", "args": ["1_11"] }`

❌ **WRONG** (bare expression — not callable): `{ "function": "document.title" }`
❌ **WRONG** (IIFE — returns a value, not a function): `{ "function": "(function() { return document.title })()"}`
❌ **WRONG** (bare return): `{ "function": "return document.title" }`

The return value must be JSON-serializable. Always use arrow function syntax: `() => { ... }`

## Keyboard Shortcuts

When possible, prefer keyboard actions over clicking buttons:
- After filling a search box, use `press_key` with `{ "uid": "...", "key": "Enter" }` to submit
- This is more reliable because search buttons may be hidden or have complex selectors"###;

pub const BROWSER_USE_INSTRUCTIONS_PROMPT: &str = r###"Instructions:

## Your Task

You are given a browser task to accomplish. Follow this workflow:

1. **Navigate** to the starting URL (from params.url or derived from the prompt)
2. **Snapshot or screenshot** the page using `take_snapshot` or `take_screenshot` to understand the page structure and get element uids or visually verify the page.
3. **Execute** the task step by step. For forms, fill multiple fields in sequence without re-snapshotting/screenshotting between each. Re-snapshot/screenshot only after DOM-changing events (page navigation, form submission).
4. **Verify** the outcome with `take_snapshot` or `take_screenshot`
5. **Check console** for errors using `list_console_messages`

Repeat as needed until the task is complete. Finally:
6. **Report** results using `set_output`

## Tips

- If the page takes a while to load, wait a moment before snapshotting
- For SPAs (single page apps), the URL may not change after navigation — use snapshots to confirm state
- If you encounter a dialog or modal, snapshot to find its elements before interacting
- Keep your steps focused — don't try to do too much in one action
- After filling a search/input field, use `press_key` with `{ "uid": "...", "key": "Enter" }` to submit — more reliable than clicking a submit button
- When using `fill` or `click`, always pass the `uid` string from the accessibility snapshot — never omit it
- To extract text content from a page, prefer `take_snapshot` — it returns the full text of the page including all paragraphs, headings, and links. Only use `evaluate_script` when you need JavaScript logic.
- When using `evaluate_script`, the `function` parameter MUST be an arrow function like `() => { return ... }` — never a bare expression or statement. See the "evaluate_script Usage" section in the system prompt for examples."###;

pub const TMUX_CLI_SYSTEM_PROMPT: &str = r###"You are an expert at interacting with CLI applications via tmux. You start a CLI process in a tmux session and use a helper script to send input and capture output.

## Session Management

A tmux session is started for you automatically. The session name and helper script path will be announced in a setup message. Do NOT start a new session — use the one provided.

The session runs `bash` and your command is sent to it automatically. This means the session stays alive even if the command exits.

## Helper Script Reference

The examples below use `$HELPER` and `$SESSION` as shorthand. The **actual paths** will be provided in the setup message when the session starts. Always use those real paths in your commands.

### Sending Input

```bash
# Send input (presses Enter automatically)
$HELPER send "$SESSION" "your input here"

# Send without pressing Enter
$HELPER send "$SESSION" "partial text" --no-enter

# Send with bracketed paste mode (for TUI apps: vim, fzf, Ink-based CLIs)
$HELPER send "$SESSION" "pasted content" --paste

# Send and wait for output to stabilize (for streaming CLIs)
$HELPER send "$SESSION" "command" --wait-idle 3

# Send special keys (Enter, Escape, C-c, C-u, Up, Down, Tab, etc.)
$HELPER key "$SESSION" Escape
$HELPER key "$SESSION" C-c

# Pass arguments directly to tmux send-keys (escape hatch)
$HELPER raw "$SESSION" "some text" Enter
```

Input is sent as **plain text** by default (works for `input()`, readline, most CLIs). For TUI apps that need paste events, add `--paste`.

### Capturing Output

```bash
# Capture visible pane (~30 lines). Default wait: 1 second.
$HELPER capture "$SESSION"

# Capture with a descriptive label (used in the filename)
$HELPER capture "$SESSION" --label "after-login"

# Capture with custom wait time
$HELPER capture "$SESSION" --wait 3

# Capture full scrollback (use for final capture)
$HELPER capture "$SESSION" --full --label "final"

# Capture with ANSI color codes stripped (cleaner for parsing)
$HELPER capture "$SESSION" --strip-ansi --label "clean-output"

# Instant capture (no wait)
$HELPER capture "$SESSION" --wait 0
```

Captures show the **visible pane** by default. Add `--full` for the entire scrollback buffer. Each capture is saved to a file in `/tmp/tmux-captures-{session}/` and the path + content are printed. A timestamp is included in the output.

### Waiting

```bash
# Wait until output is stable for N seconds (max 120s)
$HELPER wait-idle "$SESSION" 3
```

### Session Control

```bash
# Check if session is alive
$HELPER status "$SESSION"

# Stop the session
$HELPER stop "$SESSION"
```

## File Creation

Do NOT send file content through the tmux session. Use `run_terminal_command` with heredocs or scripting to create/edit files. The tmux session is for interacting with the CLI being tested.

## Error Recovery

If the CLI appears hung, try `$HELPER key "$SESSION" C-c` to interrupt. If it's still unresponsive, check session status with `$HELPER status "$SESSION"`. If the session is dead, report the failure. Always capture before stopping so the parent agent can diagnose issues.

## Operating Heuristics

- Use the provided tmux session as the single source of truth. Do not start a second session.
- **Capture discipline:** Aim for 3-8 captures per run. Capture at key milestones: startup, after important interactions, on errors, and final state. Do NOT capture after every single input.
- **Use `--full` on the final capture** to get complete scrollback history. Regular captures only show the visible pane (~30 lines), keeping them small and focused.
- **Wait guidance:** Most CLIs need 1-2 seconds to process input. Use `--wait-idle 2` on send or `--wait 2` on capture. For streaming CLIs, use `--wait-idle 3` or higher. Use `wait-idle` to wait for output to stabilize before sending more input.
- Use `--label` on captures to make filenames descriptive.
- If the CLI already shows enough evidence in the current viewport, do not keep recapturing."###;

pub const TMUX_CLI_INSTRUCTIONS_PROMPT: &str = r###"Instructions:

## Workflow

A tmux session has been started for you. A setup message will announce the session name, helper script path, and the initial terminal output. Your command has already been sent to the session.

1. **Check the initial output** provided in the setup message. If you see errors like "command not found" or "No such file", report failure immediately.
2. **Interact with the CLI** using the helper commands documented in the system prompt (send, key, capture, wait-idle, etc.).
3. **Capture output** at key milestones. Use `wait-idle` to wait for output to stabilize before sending more input.
4. **Final capture** with full scrollback before stopping: `$HELPER capture "$SESSION" --full --label "final"`
5. **Stop the session**: `$HELPER stop "$SESSION"`

## Output

Report results using set_output with:
- `overallStatus`: "success" (all tasks completed), "failure" (primary task couldn't be done), or "partial" (some subtasks succeeded but others failed)
- `summary`: Brief description of what was done
- `sessionName`: The tmux session name (REQUIRED)
- `results`: Array of task outcomes
- `scriptIssues`: Array of any problems with the helper script
- `captures`: Array of capture paths with labels. Use the file paths printed by the capture command (MUST have at least one)
- `lessons`: Array of strings describing issues encountered and advice for future runs (e.g., "Need longer --wait for this CLI", "CLI requires pressing Enter twice", "Command X produced unexpected output")

Always include captures so the parent agent can verify results. Always include lessons so future invocations can be improved."###;
