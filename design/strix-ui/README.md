# Strix — UI design (bản sao từ Canvas)

Bản sao nguyên trạng của artifact thiết kế giao diện:
https://claude.ai/artifact/1j5FGQ8wwK37bfSwaEZhQH (lấy ngày 2026-12-06, version 1796417009-2084).

- `*.dc.html`: mỗi file là một board (màn hình) của canvas. Chúng nạp `./support.js` do runtime Canvas cung cấp,
  nên mở trực tiếp bằng trình duyệt sẽ không dựng được; dùng làm tài liệu tham chiếu (màu, spacing, layout, copy).
- `canvas.json`: vị trí, kích thước, tên trang của từng board.
- Token màu/chữ: xem `Tokens.dc.html` (theme `mist` và `night`, font Be Vietnam Pro + JetBrains Mono).

Khi thiết kế và `docs/decisions.md` khác nhau, `docs/decisions.md` mới hơn.
