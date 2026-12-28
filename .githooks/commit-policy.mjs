// Match identities only in credit contexts. Provider names in technical prose are fine.
const identity = new RegExp(String.raw`(?:\b(?:claude(?:code)?|anthropic|fable|opus|sonnet|haiku|codex|openai|chatgpt|gpt|astra|terra|gemini|antigravity|deepmind|carbon|neon|hydrogen|cursor(?:agent)?|copilot|opencode|grok|composer|x\.?ai|deepseek|kimi|mistral|perplexity|windsurf|aider|(?<!\.)ai|llm|agents?|bots?)\b|\[bot\]|@bots\.|@backoffice\.invalid\b|(?:dependa|renovate|github|claude|codex|cursor|ai|ro)bot\b)`, "i");
const creditIdentity = new RegExp(identity.source + String.raw`|\bsol\b`, "i");
const activeCredit = new RegExp("(?:" + creditIdentity.source + ")" + String.raw`(?:\s+(?:code|agent|assistant))?\s+(?:wrote|authored|built|created|implemented|generated|reviewed|committed|developed)\s+(?:this|the\s+(?:change|patch|commit|code))\b`, "i");
const mailbox = new RegExp(String.raw`(?:\b(?:claude|noreply)@anthropic\.com|\b(?:codex|noreply)@openai\.com|\bcursoragent@cursor\.com|\bcopilot@github\.com|(?<![\w.+-])agents?@[\w.-]+\.[a-z]+|(?:[<(\[](?!user-agent@)|\b(?:coding|ai|code|context|assistant)-)[\w.+-]*\bagents?@[\w.-]+\.[a-z]+|@backoffice\.invalid)\b`, "i");
const forbidden = new RegExp(String.raw`\b(?:co[\s_-]*authored[\s_-]*by\s*[:=]|ai[\s_-]*co[\s_-]*author\b|generated\s+with\b)|(?:^|\n)\s*(?:agent|ai)[\s-]+generated\b|🤖\s*generated|\btimi['’]?s\s+coding\s+agents?\b|\b(?:ai|automated|coding)\s+(?:coding\s+)?(?:assistant|agent)\s*[<(\[][^\n>)\]]*@`, "i");

// A credit marker and a named contributor on the same logical line are
// sufficient. Do not guess whether the text describes a change or its inputs.
const credit = new RegExp(String.raw`\b(?:generated|written|built|made|created|implemented|developed|authored|committed|reviewed|signed[- ]off|helped|assisted|suggested|tested|verified|approved|pair[- ]programmed|paired|powered|done|end[- ]to[- ]end)[\s_-]+(?:by|with)\b|\bthanks\s+to\b|\b(?:author|committer|credit)\s*:|(?:^[ \t>*#_-]*(?:[a-z0-9]+[-_])*|[\s[(](?:(?:ai|coding|code|review|implementation|co)[- ])*)(?:agent|assistant)\s*:`, "i");
const signature = new RegExp(String.raw`^[ \t>*#_-]*(?:ai|automated|coding)\s+(?:coding\s+)?(?:assistant|agent)\b[^\n]*[:<(\[]\s*[\w.+-]+@[\w.-]+`, "im");

// These complete phrases describe UI and database concepts.
const cursorTerm = new RegExp(String.raw`^(?:built\s+with|created\s+by)\s+cursor\s+(?:pagination|position)[.!]?\s*$`, "i");

export function rejectsCommit(message, identities) {
  if (identities.some(value => identity.test(value))) return true;
  const normalized = message.normalize("NFKC");
  // Unfold trailer continuations, including a value on its own line.
  const text = normalized.replace(/\r?\n[ \t]/g, " ")
    .replace(/([:=]|\bby|\bwith|\bthanks)\r?\n/gi, "$1 ");
  // Unfolding must never hide a standalone signature or trailer.
  return [normalized, text].some(hasCredit);
}

function hasCredit(text) {
  if (forbidden.test(text) || mailbox.test(text) || activeCredit.test(text) || signature.test(text)) return true;
  return text.split("\n").some(line => {
    const marker = credit.exec(line);
    if (!marker) return false;
    if (cursorTerm.test(line.slice(marker.index))) return false;
    return creditIdentity.test(line.slice(marker.index + marker[0].length));
  });
}
