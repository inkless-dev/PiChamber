// Pi extension: a scripted "fixtures" model for recording native-client fixtures.
// Installed into a throwaway project by record.mjs. Each prompt starts with a keyword
// that picks a script; replies stream at a realistic rate through Pi's faux provider.
import { fauxProvider, fauxAssistantMessage, fauxText, fauxThinking, fauxToolCall } from '@earendil-works/pi-ai';

const MARKDOWN = `# Release checklist

Here's what I found after reading the **billing client** and the retry helper.

## Summary

- The retry loop uses \`setTimeout\` with a fixed delay, so bursts of 429s pile up.
- \`fetchInvoice\` swallows network errors and returns \`null\`.
- Tests cover the happy path only.

> Backoff should grow exponentially and stop after a cap, otherwise a bad deploy can hammer the API.

### Proposed change

\`\`\`ts
export async function withBackoff<T>(fn: () => Promise<T>, { retries = 5, base = 200 } = {}): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try {
      return await fn();
    } catch (error) {
      if (attempt >= retries) throw error;
      const delay = Math.min(base * 2 ** attempt, 5_000) * (0.5 + Math.random());
      await new Promise((resolve) => setTimeout(resolve, delay));
    }
  }
}
\`\`\`

| Case | Before | After |
| --- | --- | --- |
| 429 burst | 50 retries/s | ≤ 5 retries, capped |
| Network error | returns \`null\` | throws after retries |
| Success | unchanged | unchanged |

1. Replace the fixed delay with \`withBackoff\`.
2. Throw instead of returning \`null\`.
3. Add tests for the 429 and network-error cases.

\`\`\`bash
bun test billing --watch
\`\`\`

See [the retry docs](https://example.com/retry) for the policy. That's everything; want me to make the change?`;

const THINKING = `The user wants to know why the settings test fails. Let me look at the expectation in settings.test.js and compare it with the default in settings.ts. The test expects autosave to be false, but the default was flipped to true in the last commit. So either the test or the default is wrong. I should check the commit message to see which one was intended before suggesting a fix.`;

const longReply = () => {
  const parts = [];
  for (let i = 1; parts.join('\n\n').length < 50_000; i++) {
    parts.push(`## Section ${i}\n\nParagraph ${i} explains one part of the change in plain words, with \`inline code\`, a **bold phrase** and an _emphasised_ one, so the renderer has real inline runs to lay out while the text streams in.`);
    if (i % 3 === 0) parts.push('```rust\nfn section_' + i + '(input: &str) -> usize {\n    input.lines().filter(|line| !line.trim().is_empty()).count()\n}\n```');
    if (i % 5 === 0) parts.push('- first point\n- second point with `code`\n- third point\n  - nested point');
    if (i % 7 === 0) parts.push('| col a | col b | col c |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |');
  }
  return parts.join('\n\n');
};

const keyword = (context) => {
  const user = [...context.messages].reverse().find((m) => m.role === 'user');
  const text = typeof user?.content === 'string' ? user.content : (user?.content ?? []).map((p) => p.text ?? '').join('');
  return text.trim().split(/\s+/)[0]?.toLowerCase() ?? '';
};

const toolResultsSinceUser = (context) => {
  const i = context.messages.findLastIndex((m) => m.role === 'user');
  return context.messages.slice(i).filter((m) => m.role === 'toolResult').length;
};

const respond = (context) => {
  switch (keyword(context)) {
    case 'markdown':
      return fauxAssistantMessage(MARKDOWN);
    case 'thinking':
      return fauxAssistantMessage([fauxThinking(THINKING), fauxText('The test still expects `autosave: false`, but the default changed to `true`. Update the expectation or revert the default.')]);
    case 'tools': {
      const done = toolResultsSinceUser(context);
      if (done === 0) return fauxAssistantMessage([fauxText('Let me look at the project first.'), fauxToolCall('bash', { command: 'ls -la && git status --short' })], { stopReason: 'toolUse' });
      if (done === 1) return fauxAssistantMessage([fauxToolCall('read', { path: 'README.md' })], { stopReason: 'toolUse' });
      if (done === 2) return fauxAssistantMessage([fauxToolCall('write', { path: 'NOTES.md', content: '# Notes\n\n- checked the project\n' })], { stopReason: 'toolUse' });
      if (done === 3) return fauxAssistantMessage([fauxToolCall('edit', { path: 'NOTES.md', edits: [{ oldText: '- checked the project', newText: '- checked the project\n- wrote these notes' }] })], { stopReason: 'toolUse' });
      return fauxAssistantMessage('Done: I listed the project, read the README, and wrote `NOTES.md`.');
    }
    case 'long':
      return fauxAssistantMessage(longReply());
    case 'error':
      return fauxAssistantMessage('Partial answer before the provider failed', { stopReason: 'error', errorMessage: 'Provider returned 529: overloaded' });
    default:
      return fauxAssistantMessage(`Echo: ${keyword(context)}`);
  }
};

export default function (pi) {
  const faux = fauxProvider({
    provider: 'fixtures',
    models: [{ id: 'fixture-model', name: 'Fixture Model', reasoning: true, cost: { input: 3, output: 15, cacheRead: 0.3, cacheWrite: 3.75 }, contextWindow: 200000, maxTokens: 64000 }],
    tokensPerSecond: Number(process.env.PC_FIXTURE_TPS ?? 120),
    tokenSize: { min: 2, max: 7 },
  });
  faux.setResponses(Array.from({ length: 500 }, () => respond));
  pi.registerProvider(faux.provider);
}
