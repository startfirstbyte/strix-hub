-- v6 -> v7: agent by Strix itself (Claude Code or Gemini CLI running in the background)

ALTER TABLE members ADD COLUMN effort TEXT;  -- The effort level selected when opening the agent: low, medium, high, xhigh, max
