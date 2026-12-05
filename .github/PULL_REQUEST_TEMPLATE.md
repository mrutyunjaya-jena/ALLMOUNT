## Summary

- What does this PR change and why?

## Testing

- [ ] `npm --prefix apps/desktop/frontend test`
- [ ] `npm --prefix apps/desktop/frontend run build`
- [ ] `cargo test --workspace --exclude allmount-platform-windows`
- [ ] `cargo test -p allmount-platform-windows` (if WinFsp runtime is touched)

## Checklist

- [ ] No hardcoded API credentials, secrets, or session data
- [ ] Business logic remains in Rust crates rather than the React frontend
