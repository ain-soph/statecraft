# 短场景

从仓库根目录运行 Python 3。外部资源均由运行者提供，建议环境变量使用绝对路径。

- OUT_DIR 指向私有工作目录（默认 out），批次写入其 batches 子目录。BOT_WASM 指向 fasttrack/build-bots.sh 生成的日志版，RULES_INI 指向 rulesmd.ini。
- MAPS_DIR 默认是 OUT_DIR 下的 maps。准备 XMP08T2/XMP08T2.map。扩展地图池需要 LADDER_DIR 下的 maps.tsv（name、file、starts）和 HOLDOUT_TSV（name、pool，仅 dev 入选）。
- SCN_SH 是接受场景文件和输出目录两个参数的外部引擎启动器，使用 SCN_BIN 指定支持 ft_scn 的测试程序。先运行 python3 scenarios/probe_maps.py 缓存出生点与地形。zt_maps.py 可额外探测桥梁。x14 下的三个文本用例可单独传给启动器。

```sh
python3 scenarios/gen_scn.py --batch demo --families roles --variants 4 --arms base,s_amove
while IFS="$(printf '\t')" read -r scene dest; do
    "$SCN_SH" "$scene" "$dest"
    echo "$?" > "$dest.exit"
done < "${OUT_DIR:-out}/batches/demo/jobs.tsv"
python3 scenarios/post_scn.py demo
python3 scenarios/post_combat.py demo
```

combat_runs.tsv 保留逐局记录。combat_ab.tsv 的差值为第一臂减第二臂，combat_asserts.tsv 区分通过、失败和不可判定。批次包含地图副本和 bot，请留在私有目录。

停机或日志无效的局只作诊断，不计入 combat_ab 的有效配对和 combat_asserts 的通过、失败及不可判定数。停机列按臂统计，零有效配对时省略该对比行。

攻击单位的 trade 奖励取 min(1, (敌损价值 + 500) / (己损价值 + 500))。双方零损时不给奖励，交换比和断言记为不可判定。断言用未舍入的比值，xr 展示两位小数。建筑保护等任务仍可使用 survive，单位存活率可作观察指标。修改评分后重新生成批次，旧 JSON 会保留旧权重和断言。
