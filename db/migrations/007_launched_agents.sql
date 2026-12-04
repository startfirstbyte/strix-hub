-- v6 -> v7: agent do Strix tự mở (Claude Code hoặc Gemini CLI chạy nền)

ALTER TABLE members ADD COLUMN effort TEXT;  -- mức effort đã chọn khi mở agent: low, medium, high, xhigh, max
