# 本地补丁

这是 crates.io 上的 `ironcalc_base` 0.9.1，只改了一处，并去掉了 `src/test`：

- `src/actions.rs` 的 `move_cell`：插入、删除行列时直接搬移非公式单元格。
  原实现把值转成文本再重新解析，文本型的 `003` 会变成数字 3，18 位身份证号会丢精度。

上游修复后，删除本目录和根 `Cargo.toml` 里的 `[patch.crates-io]` 即可。
