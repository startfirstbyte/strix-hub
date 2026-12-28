/** Each argument as its own item, so the user sees where one ends and the next starts. */
export default function McpArguments({ args }: { args: readonly string[] }) {
  if (args.length === 0) return "None";
  return (
    <ol aria-label="Arguments">
      {args.map((argument, index) => (
        // rules-check: allow ts-12-index-key an argument is identified by its position, and items hold no state
        <li key={index}>
          <code className="mcp-part">{argument || '""'}</code>
        </li>
      ))}
    </ol>
  );
}
