#!/usr/bin/env python3
"""Generate compressed Unicode/CLDR emoji catalog and Hanzi-to-pinyin lookup table.

Sources:
- Emojibase (MIT): https://github.com/milesj/emojibase (Unicode 16.0 + CLDR en/zh + GitHub/Emojibase shortcodes)
- Curated Chinese colloquial/meme aliases, Gitmoji/developer terms, and Symbols/Kaomoji subset.

Run with:
    uv run --with pypinyin python scripts/generate_emoji_data.py
"""

from __future__ import annotations

import gzip
import json
from pathlib import Path
import sys
import urllib.request

from pypinyin import Style, pinyin

REPO = Path(__file__).resolve().parents[1]
OUT_DIR = REPO / "crates" / "toolbox-emoji" / "data"

EMOJIBASE_BASE = "https://raw.githubusercontent.com/milesj/emojibase/master/packages/data"
SOURCES = {
    "en": f"{EMOJIBASE_BASE}/en/compact.raw.json",
    "zh": f"{EMOJIBASE_BASE}/zh/compact.raw.json",
    "github": f"{EMOJIBASE_BASE}/en/shortcodes/github.raw.json",
    "emojibase": f"{EMOJIBASE_BASE}/en/shortcodes/emojibase.raw.json",
}

# Map Emojibase group index -> Sean Toolbox category index (0..=9).
# Group 2 (Component: bare skin tones/hair) and None (bare regional indicators) are excluded.
GROUP_MAP = {
    0: 0,  # Smileys & Emotion
    1: 1,  # People & Body
    3: 2,  # Animals & Nature
    4: 3,  # Food & Drink
    5: 4,  # Travel & Places
    6: 5,  # Activities
    7: 6,  # Objects
    8: 7,  # Symbols
    9: 8,  # Flags
}
EXTRA_CATEGORY = 9  # Curated Symbols & Kaomoji

# Curated Chinese colloquial/meme aliases + Gitmoji/developer keywords keyed by base hexcode.
CURATED_ALIASES: dict[str, list[str]] = {
    # Smileys & colloquial Chinese memes
    "1F600": ["哈哈", "开心", "大笑", "笑死", "乐了"],
    "1F602": ["笑哭", "笑死", "绷不住", "破防笑", "绝了", "哈哈哈哈", "lol", "lmao"],
    "1F923": ["笑到打滚", "笑死我了", "狂笑", "哈哈哈哈", "rofl", "lmao"],
    "1F642": ["礼貌微笑", "微笑死亡", "假笑", "呵呵", "死亡微笑", "礼貌"],
    "1F643": ["倒立微笑", "无语微笑", "麻了", "破防", "苦笑", "微笑"],
    "1FAE0": ["融化", "麻了", "社死", "崩溃", "加班崩溃", "融化了", "顶不住", "摆烂"],
    "1F609": ["眨眼", "懂的都懂", "暗示", "wink"],
    "1F60A": ["开心", "微笑", "满意", "谢谢", "暖心"],
    "1F607": ["天使", "无辜", "乖巧", "纯洁", "圣人"],
    "1F970": ["爱心", "贴贴", "喜欢", "幸福", "甜"],
    "1F60D": ["花痴", "真香", "爱了", "绝绝子", "好喜欢", "心动"],
    "1F929": ["星星眼", "惊艳", "崇拜", "厉害", "牛蛙", "绝绝子", "yyds"],
    "1F618": ["么么哒", "亲亲", "飞吻", "比心"],
    "1F60B": ["真香", "好吃", "干饭", "馋了", "美味"],
    "1F61C": ["调皮", "鬼脸", "吐舌", "滑稽"],
    "1F92A": ["发疯", "疯了", "精神状态", "癫了", "滑稽"],
    "1F911": ["发财", "赚钱", "暴富", "钞能力", "富婆", "有钱", "恭喜发财"],
    "1F917": ["抱抱", "拥抱", "贴贴", "安慰", "辛苦了"],
    "1F92D": ["偷笑", "捂嘴笑", "不好意思", "嘿嘿"],
    "1FAE2": ["震惊", "捂嘴", "不敢相信", "天呐", "哇塞"],
    "1FAE3": ["偷看", "社死", "不敢看", "害羞", "暗中观察"],
    "1F914": ["思考", "沉思", "疑惑", "问号", "想想", "hmm", "让我想想"],
    "1FAE1": ["致敬", "敬礼", "收到", "好的", "明白", "尊重", "辛苦了", "respect", "o7"],
    "1F910": ["闭嘴", "保密", "不说了", "禁言"],
    "1F928": ["挑眉", "怀疑", "疑惑", "真的吗", "就这"],
    "1F610": ["面无表情", "无语", "冷漠", "麻木", "淡定"],
    "1F611": ["无语", "裂开", "沉默", "栓q", "呵呵"],
    "1F636": ["沉默", "无言以对", "装死", "静静"],
    "1F60F": ["斜眼笑", "滑稽", "邪魅", "懂的都懂", "坏笑", "哼哼"],
    "1F612": ["白眼", "无语", "嫌弃", "不爽"],
    "1F644": ["翻白眼", "无语", "离谱", "服了", "呵呵"],
    "1F62C": ["尴尬", "咬牙", "社死", "麻了", "硬着头皮"],
    "1F62E-200D-1F4A8": ["叹气", "松一口气", "累了", "心累", "好累"],
    "1F925": ["说谎", "骗人", "吹牛"],
    "1F60C": ["放松", "安心", "舒服", "惬意", "稳了"],
    "1F614": ["难过", "失落", "叹气", "emo", "沮丧"],
    "1F62A": ["困", "好困", "打瞌睡", "想睡觉", "加班"],
    "1F924": ["流口水", "真香", "馋了", "想吃", "干饭"],
    "1F634": ["睡觉", "晚安", "困了", "摸鱼", "躺平", "zzz"],
    "1F637": ["口罩", "生病", "感冒", "防护"],
    "1F912": ["发烧", "生病", "请假", "难受"],
    "1F922": ["恶心", "想吐", "受不了"],
    "1F92E": ["吐了", "恶心", "yue"],
    "1F975": ["热死了", "流汗", "好热", "上头"],
    "1F976": ["冷死了", "好冷", "冻僵", "心凉"],
    "1F974": ["晕了", "微醺", "醉了", "迷糊"],
    "1F635": ["晕", "寄了", "宕机", "死机", "加班崩溃"],
    "1F635-200D-1F4AB": ["头晕", "晕头转向", "加班崩溃", "看不懂", "宕机"],
    "1F92F": ["爆炸", "脑洞", "震惊", "破防", "炸裂", "崩溃", "mindblown"],
    "1F920": ["牛仔", "酷", "yeehaw"],
    "1F973": ["庆祝", "派对", "撒花", "恭喜", "搞定", "上线", "release"],
    "1F978": ["伪装", "暗中观察", "潜伏", "小号"],
    "1F60E": ["酷", "帅", "墨镜", "大佬", "稳了", "装逼", "cool", "deal with it"],
    "1F913": ["书呆子", "极客", "程序员", "码农", "nerd", "眼镜"],
    "1F9D0": ["审视", "盯", "暗中观察", "仔细看", "code review", "review"],
    "1F615": ["困惑", "纠结", "犹豫", "不太行"],
    "1FAE4": ["斜嘴", "无语", "勉强", "emmm", "难绷"],
    "1F61F": ["担心", "焦虑", "慌了"],
    "1F62E": ["吃惊", "震惊", "哇", "惊讶"],
    "1F632": ["震惊", "离谱", "惊呆", "天呐"],
    "1F633": ["脸红", "害羞", "社死", "震惊", "尴尬"],
    "1F97A": ["可怜", "求求", "拜托", "委屈", "泪目", "呜呜"],
    "1F979": ["感动", "泪目", "谢谢", "欣慰", "破防"],
    "1F628": ["害怕", "慌了", "吓死", "救命"],
    "1F630": ["冷汗", "汗流浃背", "慌了", "救命", "焦虑"],
    "1F625": ["无奈", "汗", "遗憾", "抱歉"],
    "1F622": ["哭", "难过", "伤心", "委屈", "呜呜"],
    "1F62D": ["大哭", "破防", "呜呜呜", "哭死", "太难了", "崩溃", "救命"],
    "1F631": ["尖叫", "吓死", "救命", "崩溃", "大事不好", "线上炸了", "outage"],
    "1F616": ["纠结", "痛苦", "难受", "崩溃"],
    "1F623": ["忍耐", "痛苦", "顶不住", "加班"],
    "1F61E": ["失望", "沮丧", "emo", "唉"],
    "1F613": ["流汗", "汗流浃背", "心累", "好累", "加班"],
    "1F629": ["累死了", "崩溃", "加班崩溃", "心累", "不想上班", "救命", "太难了"],
    "1F62B": ["崩溃", "疲惫", "累瘫", "加班到崩溃", "不想干了", "社畜"],
    "1F971": ["打哈欠", "困", "无聊", "摸鱼", "好困"],
    "1F624": ["生气", "哼", "不服", "气死"],
    "1F621": ["愤怒", "气死", "暴怒", "抓狂"],
    "1F620": ["生气", "怒", "不爽"],
    "1F92C": ["爆粗", "骂人", "破防", "气炸", "崩溃", "wtf", "bug"],
    "1F608": ["恶魔", "坏笑", "邪恶", "搞事"],
    "1F480": ["骷髅", "死了", "寄了", "笑死", "芭比q", "加班崩溃", "dead", "rip"],
    "1F4A9": ["大便", "狗屎", "屎山", "烂代码", "寄了", "poop", "shit"],
    "1F921": ["小丑", "小丑竟是我自己", "clown", "搞笑", "愚蠢"],
    "1F47B": ["幽灵", "鬼", "摸鱼", "隐身", "溜了", "ghost"],
    "1F47D": ["外星人", "怪人", "alien"],
    "1F916": ["机器人", "ai", "bot", "自动化", "agent", "llm"],
    "1F638": ["猫笑", "可爱", "哈哈"],
    "1F648": ["非礼勿视", "捂眼", "没眼看", "社死", "不敢看", "尴尬"],
    "1F649": ["非礼勿听", "不听不听", "装作没听见"],
    "1F64A": ["非礼勿言", "捂嘴", "说漏嘴", "闭嘴"],
    "1F605": ["苦笑", "汗颜", "尴尬", "汗流浃背", "礼貌拒绝", "不好意思", "抱歉", "嘿嘿"],
    # Gestures & People
    "1F44B": ["挥手", "你好", "拜拜", "再见", "早安", "晚安", "溜了", "润了", "hi", "bye"],
    "1F44C": ["ok", "好的", "没问题", "收到", "安排", "稳了", "搞定", "可以"],
    "1F90C": ["捏手指", "完美", "精髓", "绝了", "chef kiss"],
    "270C": ["耶", "胜利", "开心", "比耶", "peace"],
    "1F91E": ["祈祷", "保佑", "求过", "祝好运", "上岸", "fingers crossed"],
    "1F919": ["666", "牛逼", "厉害", "打电话", "稳"],
    "1F44D": ["点赞", "赞", "牛", "强", "lgtm", "收到", "好的", "同意", "批准", "approve", "+1", "666", "yyds"],
    "1F44E": ["踩", "不行", "反对", "拒绝", "-1", "reject"],
    "270A": ["加油", "冲", "拳头", "打气", "冲鸭"],
    "1F44A": ["碰拳", "加油", "干得漂亮", "兄弟", "bro"],
    "1F44F": ["鼓掌", "厉害", "牛逼", "撒花", "恭喜", "啪啪啪", "bravo", "clap"],
    "1F64C": ["举双手", "欢呼", "万岁", "太棒了", "赞美", "终于好了"],
    "1FAF6": ["比心", "爱你", "贴贴", "谢谢", "暖心"],
    "1F91D": ["握手", "合作", "成交", "达成一致", "礼貌", "deal"],
    "1F64F": ["拜托", "谢谢", "感谢", "祈祷", "辛苦了", "抱歉", "礼貌拒绝", "谢谢老板", "保佑", "上岸", "please", "thanks", "sorry"],
    "1F4AA": ["加油", "强壮", "牛逼", "冲", "努力", "硬核", "打气"],
    "1F440": ["盯", "围观", "暗中观察", "看看", "吃瓜", "插眼", "蹲", "review", "looking", "eyes"],
    "1F9E0": ["大脑", "聪明", "思考", "智慧", "脑子", "ai"],
    "1F645": ["达咩", "不行", "拒绝", "礼貌拒绝", "不可以", "禁止", "no", "nope", "reject"],
    "1F646": ["可以", "好的", "ok", "同意", "没问题"],
    "1F937": ["摊手", "耸肩", "不知道", "没办法", "摆烂", "无所谓", "shrug", "idk"],
    "1F926": ["捂脸", "扶额", "无语", "崩溃", "离谱", "服了", "facepalm"],
    "1F647": ["鞠躬", "抱歉", "对不起", "礼貌拒绝", "辛苦了", "感谢", "sorry", "apology"],
    "1F3C3": ["跑路", "溜了", "润了", "冲", "赶快", "run"],
    # Animals (Chinese memes!)
    "1F436": ["狗头", "doge", "反讽", "保命", "狗头保命", "旺财", "单身狗"],
    "1F415": ["狗", "doge", "狗头"],
    "1F431": ["猫咪", "猫猫", "喵", "吸猫", "可爱"],
    "1F42D": ["鼠鼠", "老鼠", "鼠鼠我呀"],
    "1F437": ["猪", "猪猪", "pig"],
    "1F438": ["青蛙", "牛蛙", "蛤", "pepe"],
    "1F435": ["猴子", "猿", "程序猿"],
    "1F41F": ["摸鱼", "划水", "咸鱼", "鱼", "摸了"],
    "1F420": ["摸鱼", "锦鲤", "鱼"],
    "1F419": ["章鱼", "github", "octocat"],
    "1F980": ["螃蟹", "rust", "ferris", "rustacean"],
    "1F40D": ["蛇", "python", "py"],
    "1F427": ["企鹅", "linux", "tux", "qq"],
    "1F986": ["鸭子", "冲鸭", "加油", "rubber duck"],
    "1F54A": ["鸽子", "咕咕咕", "鸽了", "放鸽子", "催更"],
    "1F41B": ["bug", "臭虫", "缺陷", "修复", "fix", "debug", "踩坑"],
    "1F41E": ["bug", "瓢虫", "debug"],
    "1F984": ["独角兽", "梦幻", "unicorn"],
    "1F410": ["山羊", "goat", "yyds", "历史最佳"],
    # Food & Drink
    "1F349": ["吃瓜", "西瓜", "围观", "吃瓜群众"],
    "1F34B": ["柠檬", "柠檬精", "酸了", "羡慕", "嫉妒"],
    "2615": ["咖啡", "咖啡续命", "提神", "加班", "早安", "摸鱼", "java", "coffee"],
    "1F9CB": ["奶茶", "续命", "快乐水", "下午茶", "boba"],
    "1F37A": ["啤酒", "干杯", "下班", "周五", "喝一杯", "beer", "cheers"],
    "1F37B": ["干杯", "碰杯", "庆祝", "团建", "下班", "cheers"],
    "1F37E": ["香槟", "庆祝", "上线", "发布", "release", "发版"],
    "1F35A": ["干饭", "米饭", "吃饭", "午饭", "晚饭"],
    "1F35C": ["拉面", "干饭", "夜宵", "加班餐"],
    "1F370": ["蛋糕", "生日", "庆祝", "甜点"],
    "1F382": ["生日快乐", "生日", "蛋糕", "birthday"],
    "1F95E": ["画饼", "大饼", "煎饼"],
    "1F9C2": ["加盐", "咸", "酸", "salty"],
    "1F37F": ["爆米花", "吃瓜", "围观", "看戏", "popcorn"],
    # Travel, Activities, Objects & Gitmoji / Developer!
    "1F680": ["火箭", "发布", "上线", "部署", "起飞", "冲", "性能", "deploy", "launch", "release", "ship", "fast"],
    "2728": ["闪光", "新功能", "特性", "亮点", "漂亮", "feat", "feature", "sparkles", "new"],
    "1F525": ["火", "热门", "牛逼", "燃", "删代码", "清理", "热修复", "lit", "hot", "fire", "remove", "prune"],
    "1F389": ["撒花", "庆祝", "恭喜", "首次提交", "发版", "搞定", "tada", "init", "congrats", "celebrate"],
    "1F4DD": ["文档", "笔记", "记录", "备忘", "更新日志", "docs", "memo", "note", "changelog"],
    "1F527": ["扳手", "配置", "工具", "修理", "设置", "config", "chore", "fix", "tool", "settings"],
    "1F528": ["锤子", "构建", "脚本", "重构", "打工人", "搬砖", "build", "hammer", "refactor"],
    "267B": ["回收", "重构", "复用", "清理", "refactor", "recycle"],
    "26A1": ["闪电", "性能", "加速", "优化", "快", "perf", "performance", "fast", "zap"],
    "1F41E": ["bug", "修bug", "debug"],
    "1F6A7": ["施工", "开发中", "半成品", "进行中", "wip", "draft", "construction"],
    "1F512": ["锁", "安全", "加密", "权限", "隐私", "security", "lock", "auth", "secret"],
    "1F511": ["钥匙", "密钥", "token", "key", "secret", "ssh"],
    "1F9EA": ["试管", "测试", "实验", "单测", "test", "experiment", "lab"],
    "2705": ["完成", "通过", "搞定", "已阅", "打卡", "确认", "对勾", "done", "pass", "ok", "ci", "check", "test"],
    "274C": ["失败", "错误", "取消", "拒绝", "禁止", "叉号", "fail", "error", "wrong", "no", "cancel"],
    "26A0": ["警告", "注意", "风险", "踩坑", "告警", "warn", "warning", "caution", "alert"],
    "1F6A8": ["警报", "紧急", "线上故障", "救火", "hotfix", "alert", "urgent", "p0", "sev0"],
    "1F4A1": ["灵感", "想法", "提示", "建议", "注意", "idea", "tip", "hint", "insight"],
    "1F4CC": ["图钉", "置顶", "固定", "标记", "mark", "pin", "bookmark", "插眼"],
    "1F516": ["书签", "收藏", "版本", "tag", "release", "bookmark", "mark", "插眼"],
    "1F4E6": ["包裹", "打包", "依赖", "构建", "发版", "package", "deps", "build", "bundle"],
    "1F69A": ["货车", "迁移", "移动", "重命名", "migrate", "move", "rename"],
    "1F5D1": ["垃圾桶", "删除", "清理", "废弃", "delete", "remove", "drop", "cleanup"],
    "1F4C8": ["上升", "增长", "数据", "监控", "指标", "metrics", "analytics", "chart", "stonks"],
    "1F4C9": ["下降", "暴跌", "亏损", "回撤", "down", "drop"],
    "1F4BB": ["电脑", "写代码", "编程", "开发", "加班", "打工人", "coding", "dev", "laptop"],
    "1F9D1-200D-1F4BB": ["程序员", "码农", "开发", "打工人", "加班", "写代码", "dev", "coder"],
    "1F3AF": ["目标", "精准", "命中", "重点", "bingo", "target", "goal", "focus"],
    "1F3C6": ["奖杯", "冠军", "成功", "成就", "牛逼", "win", "trophy", "best"],
    "1F9E7": ["红包", "恭喜发财", "过年", "谢谢老板", "奖金"],
    "1F4B0": ["钱袋", "发财", "暴富", "工资", "奖金", "预算", "money"],
    "1F4B8": ["花钱", "破产", "吃土", "烧钱", "买买买"],
    "1F4AF": ["100分", "满分", "完全同意", "稳了", "完美", "100", "perfect"],
    "2764": ["红心", "爱心", "喜欢", "感谢", "爱了", "比心", "love", "heart"],
    "1F494": ["心碎", "破防", "难过", "伤心", "裂开"],
    "1F50D": ["搜索", "查找", "排查", "调查", "search", "find", "debug", "seo"],
    "1F504": ["刷新", "同步", "重试", "循环", "merge", "sync", "retry", "refresh"],
    "1F517": ["链接", "关联", "引用", "url", "link"],
    "1F4CE": ["附件", "回形针", "文件", "attach"],
    "1F4C1": ["文件夹", "目录", "项目", "folder", "dir"],
    "1F4C4": ["文件", "文档", "报告", "file", "doc"],
    "23F3": ["沙漏", "等待", "加载中", "排队", "慢", "pending", "wait", "loading"],
    "23F0": ["闹钟", "提醒", "截止", "ddl", "催更", "deadline", "alarm", "remind"],
    "1F4A4": ["睡觉", "晚安", "摸鱼", "休眠", "zzz", "sleep"],
    "1F4AC": ["评论", "讨论", "消息", "沟通", "comment", "chat", "discuss"],
    "1F4E2": ["公告", "通知", "广播", "官宣", "announce"],
    "1F3A8": ["调色盘", "样式", "ui", "设计", "美化", "style", "ui", "design", "format"],
    "1F9F9": ["扫帚", "清理", "重构", "打扫", "cleanup", "lint", "chore"],
    "1FA79": ["创可贴", "临时修复", "补丁", "patch", "hotfix", "workaround"],
    "1F9F1": ["砖头", "搬砖", "打工人", "基建", "infra"],
    "1F3D7": ["架构", "脚手架", "重构", "arch", "architecture", "scaffold"],
    "1F4A5": ["爆炸", "破坏性变更", "炸了", "冲突", "breaking", "boom", "crash"],
    "2B50": ["星星", "收藏", "推荐", "精选", "好评", "star", "favorite", "featured"],
    "1F31F": ["闪亮", "优秀", "推荐", "亮点", "star"],
    "1F308": ["彩虹", "美好", "希望", "rainbow"],
    "2600": ["太阳", "早安", "晴天", "阳光", "morning"],
    "1F319": ["月亮", "晚安", "熬夜", "加班", "night"],
}

# Curated useful Unicode symbols & kaomoji (Category 9).
CURATED_EXTRAS: list[dict] = [
    # Arrows & Navigation
    {"id": "sym_arrow_right", "glyph": "→", "en": "right arrow", "zh": "右箭头", "en_kw": ["arrow", "right", "next", "to"], "zh_kw": ["箭头", "向右", "推导", "指向"], "sc": ["arrow_right_sym"]},
    {"id": "sym_arrow_left", "glyph": "←", "en": "left arrow", "zh": "左箭头", "en_kw": ["arrow", "left", "back", "from"], "zh_kw": ["箭头", "向左", "返回"], "sc": ["arrow_left_sym"]},
    {"id": "sym_arrow_up", "glyph": "↑", "en": "up arrow", "zh": "上箭头", "en_kw": ["arrow", "up", "increase"], "zh_kw": ["箭头", "向上", "上升"], "sc": ["arrow_up_sym"]},
    {"id": "sym_arrow_down", "glyph": "↓", "en": "down arrow", "zh": "下箭头", "en_kw": ["arrow", "down", "decrease"], "zh_kw": ["箭头", "向下", "下降"], "sc": ["arrow_down_sym"]},
    {"id": "sym_arrow_both", "glyph": "↔", "en": "left right arrow", "zh": "双向箭头", "en_kw": ["arrow", "both", "sync", "swap"], "zh_kw": ["箭头", "双向", "同步", "互换"], "sc": ["arrow_lr"]},
    {"id": "sym_implies", "glyph": "⇒", "en": "rightwards double arrow", "zh": "双线右箭头", "en_kw": ["implies", "arrow", "then", "double"], "zh_kw": ["蕴含", "推出", "双箭头"], "sc": ["implies"]},
    {"id": "sym_iff", "glyph": "⇔", "en": "left right double arrow", "zh": "等价双箭头", "en_kw": ["iff", "equivalent", "double"], "zh_kw": ["等价", "充要", "双向"], "sc": ["iff"]},
    {"id": "sym_return_arrow", "glyph": "↵", "en": "carriage return arrow", "zh": "回车箭头", "en_kw": ["enter", "return", "newline"], "zh_kw": ["回车", "换行"], "sc": ["return_sym"]},
    # Checkmarks & Punctuation
    {"id": "sym_check", "glyph": "✓", "en": "check mark", "zh": "对勾", "en_kw": ["check", "ok", "done", "tick", "yes"], "zh_kw": ["勾", "正确", "完成", "通过"], "sc": ["check_sym"]},
    {"id": "sym_check_heavy", "glyph": "✔", "en": "heavy check mark", "zh": "粗对勾", "en_kw": ["check", "ok", "done", "heavy"], "zh_kw": ["粗勾", "正确", "完成"], "sc": ["heavy_check"]},
    {"id": "sym_cross", "glyph": "✕", "en": "multiplication x", "zh": "叉号", "en_kw": ["cross", "close", "no", "wrong", "cancel"], "zh_kw": ["叉", "错误", "关闭", "取消"], "sc": ["cross_sym"]},
    {"id": "sym_bullet", "glyph": "•", "en": "bullet", "zh": "圆点", "en_kw": ["bullet", "dot", "list"], "zh_kw": ["项目符号", "黑点", "列表点"], "sc": ["bullet"]},
    {"id": "sym_middot", "glyph": "·", "en": "middle dot", "zh": "间隔号", "en_kw": ["middot", "dot", "separator"], "zh_kw": ["中点", "分隔符", "间隔点"], "sc": ["middot"]},
    {"id": "sym_ellipsis", "glyph": "…", "en": "horizontal ellipsis", "zh": "省略号", "en_kw": ["ellipsis", "dots", "more"], "zh_kw": ["省略号", "等等"], "sc": ["ellipsis"]},
    {"id": "sym_em_dash", "glyph": "—", "en": "em dash", "zh": "破折号", "en_kw": ["dash", "emdash", "line"], "zh_kw": ["破折号", "长横线"], "sc": ["emdash"]},
    {"id": "sym_en_dash", "glyph": "–", "en": "en dash", "zh": "连接号", "en_kw": ["dash", "endash", "range"], "zh_kw": ["连接号", "短横线", "范围"], "sc": ["endash"]},
    {"id": "sym_star_filled", "glyph": "★", "en": "black star", "zh": "实心星", "en_kw": ["star", "favorite", "rating"], "zh_kw": ["星星", "实心星", "五星", "收藏"], "sc": ["star_solid"]},
    {"id": "sym_star_outline", "glyph": "☆", "en": "white star", "zh": "空心星", "en_kw": ["star", "outline", "rating"], "zh_kw": ["星星", "空心星"], "sc": ["star_outline"]},
    {"id": "sym_heart_sym", "glyph": "♥", "en": "heart suit", "zh": "黑桃红心", "en_kw": ["heart", "love", "card"], "zh_kw": ["红心", "爱心", "扑克"], "sc": ["heart_sym"]},
    # Math & Units
    {"id": "sym_plusminus", "glyph": "±", "en": "plus-minus sign", "zh": "正负号", "en_kw": ["plus", "minus", "math", "tolerance"], "zh_kw": ["正负", "误差", "数学"], "sc": ["plusminus"]},
    {"id": "sym_multiply", "glyph": "×", "en": "multiplication sign", "zh": "乘号", "en_kw": ["times", "multiply", "math", "resolution"], "zh_kw": ["乘号", "乘以", "分辨率"], "sc": ["times"]},
    {"id": "sym_divide", "glyph": "÷", "en": "division sign", "zh": "除号", "en_kw": ["divide", "math"], "zh_kw": ["除号", "除以"], "sc": ["divide"]},
    {"id": "sym_approx", "glyph": "≈", "en": "almost equal to", "zh": "约等于", "en_kw": ["approx", "about", "equal", "math"], "zh_kw": ["约等于", "大约", "近似"], "sc": ["approx"]},
    {"id": "sym_neq", "glyph": "≠", "en": "not equal to", "zh": "不等于", "en_kw": ["not equal", "neq", "diff", "math"], "zh_kw": ["不等于", "不同"], "sc": ["neq"]},
    {"id": "sym_lte", "glyph": "≤", "en": "less-than or equal to", "zh": "小于等于", "en_kw": ["less", "equal", "lte", "math"], "zh_kw": ["小于等于", "不超过"], "sc": ["lte"]},
    {"id": "sym_gte", "glyph": "≥", "en": "greater-than or equal to", "zh": "大于等于", "en_kw": ["greater", "equal", "gte", "math"], "zh_kw": ["大于等于", "不少于"], "sc": ["gte"]},
    {"id": "sym_infinity", "glyph": "∞", "en": "infinity", "zh": "无穷大", "en_kw": ["infinity", "forever", "loop", "math"], "zh_kw": ["无限", "无穷", "永远"], "sc": ["infinity"]},
    {"id": "sym_degree", "glyph": "°", "en": "degree sign", "zh": "度数符号", "en_kw": ["degree", "temperature", "angle"], "zh_kw": ["度", "温度", "角度", "摄氏度"], "sc": ["degree"]},
    {"id": "sym_celsius", "glyph": "℃", "en": "degree celsius", "zh": "摄氏度", "en_kw": ["celsius", "temperature", "degree"], "zh_kw": ["摄氏度", "温度"], "sc": ["celsius"]},
    {"id": "sym_micro", "glyph": "µ", "en": "micro sign", "zh": "微米符号", "en_kw": ["micro", "mu", "unit"], "zh_kw": ["微", "微秒", "微米"], "sc": ["micro"]},
    {"id": "sym_pi", "glyph": "π", "en": "greek small letter pi", "zh": "圆周率", "en_kw": ["pi", "math", "greek"], "zh_kw": ["派", "圆周率", "数学"], "sc": ["pi"]},
    {"id": "sym_delta", "glyph": "Δ", "en": "greek capital letter delta", "zh": "增量 Delta", "en_kw": ["delta", "diff", "change", "math"], "zh_kw": ["增量", "变化量", "差值"], "sc": ["delta"]},
    {"id": "sym_sum", "glyph": "∑", "en": "n-ary summation", "zh": "求和符号", "en_kw": ["sum", "sigma", "math"], "zh_kw": ["求和", "总和"], "sc": ["sum"]},
    # Currency & Legal
    {"id": "sym_yuan", "glyph": "¥", "en": "yen / yuan sign", "zh": "人民币符号", "en_kw": ["yen", "yuan", "rmb", "cny", "currency", "money"], "zh_kw": ["人民币", "日元", "元", "价格"], "sc": ["yuan", "rmb"]},
    {"id": "sym_euro", "glyph": "€", "en": "euro sign", "zh": "欧元符号", "en_kw": ["euro", "eur", "currency", "money"], "zh_kw": ["欧元", "货币"], "sc": ["euro"]},
    {"id": "sym_pound", "glyph": "£", "en": "pound sign", "zh": "英镑符号", "en_kw": ["pound", "gbp", "currency", "money"], "zh_kw": ["英镑", "货币"], "sc": ["pound"]},
    {"id": "sym_copyright", "glyph": "©", "en": "copyright sign", "zh": "版权符号", "en_kw": ["copyright", "legal"], "zh_kw": ["版权", "著作权"], "sc": ["copyright_sym"]},
    {"id": "sym_registered", "glyph": "®", "en": "registered sign", "zh": "注册商标", "en_kw": ["registered", "trademark", "legal"], "zh_kw": ["注册商标", "商标"], "sc": ["registered_sym"]},
    {"id": "sym_trademark", "glyph": "™", "en": "trade mark sign", "zh": "商标符号", "en_kw": ["trademark", "tm", "legal"], "zh_kw": ["商标"], "sc": ["tm_sym"]},
    {"id": "sym_section", "glyph": "§", "en": "section sign", "zh": "章节符号", "en_kw": ["section", "paragraph", "legal"], "zh_kw": ["章节", "条款"], "sc": ["section"]},
    # Keyboard symbols (macOS / Docs)
    {"id": "sym_cmd", "glyph": "⌘", "en": "command key", "zh": "Command 键", "en_kw": ["command", "cmd", "mac", "key", "shortcut"], "zh_kw": ["命令键", "快捷键", "苹果键"], "sc": ["cmd"]},
    {"id": "sym_opt", "glyph": "⌥", "en": "option key", "zh": "Option 键", "en_kw": ["option", "alt", "mac", "key"], "zh_kw": ["选项键", "快捷键"], "sc": ["opt"]},
    {"id": "sym_ctrl", "glyph": "⌃", "en": "control key", "zh": "Control 键", "en_kw": ["control", "ctrl", "key"], "zh_kw": ["控制键", "快捷键"], "sc": ["ctrl"]},
    {"id": "sym_shift", "glyph": "⇧", "en": "shift key", "zh": "Shift 键", "en_kw": ["shift", "key", "shortcut"], "zh_kw": ["上档键", "快捷键"], "sc": ["shift"]},
    {"id": "sym_enter", "glyph": "⏎", "en": "return key", "zh": "回车键", "en_kw": ["enter", "return", "key"], "zh_kw": ["回车键", "确认键"], "sc": ["enter_key"]},
    {"id": "sym_backspace", "glyph": "⌫", "en": "backspace key", "zh": "退格键", "en_kw": ["backspace", "delete", "key"], "zh_kw": ["退格键", "删除键"], "sc": ["backspace"]},
    {"id": "sym_tab", "glyph": "⇥", "en": "tab key", "zh": "制表键", "en_kw": ["tab", "key"], "zh_kw": ["制表键", "缩进"], "sc": ["tab_key"]},
    # Curated Kaomoji
    {"id": "kao_shrug", "glyph": "¯\\_(ツ)_/¯", "en": "shrug kaomoji", "zh": "摊手颜文字", "en_kw": ["shrug", "idk", "kaomoji", "whatever"], "zh_kw": ["摊手", "耸肩", "不知道", "摆烂", "颜文字"], "sc": ["shrug_kao"]},
    {"id": "kao_tableflip", "glyph": "(╯°□°）╯︵ ┻━┻", "en": "table flip kaomoji", "zh": "掀桌颜文字", "en_kw": ["tableflip", "angry", "rage", "kaomoji"], "zh_kw": ["掀桌", "翻桌", "气死", "崩溃", "颜文字"], "sc": ["tableflip"]},
    {"id": "kao_unflip", "glyph": "┬─┬ノ( º _ ºノ)", "en": "put table back kaomoji", "zh": "放好桌子颜文字", "en_kw": ["unflip", "calm", "table", "kaomoji"], "zh_kw": ["放回桌子", "冷静", "淡定", "颜文字"], "sc": ["unflip"]},
    {"id": "kao_hug", "glyph": "(づ｡◕‿‿◕｡)づ", "en": "hug kaomoji", "zh": "抱抱颜文字", "en_kw": ["hug", "cute", "kaomoji"], "zh_kw": ["抱抱", "贴贴", "可爱", "颜文字"], "sc": ["hug_kao"]},
    {"id": "kao_cry", "glyph": "(ಥ_ಥ)", "en": "crying kaomoji", "zh": "流泪颜文字", "en_kw": ["cry", "sad", "tears", "kaomoji"], "zh_kw": ["哭", "泪目", "破防", "难过", "颜文字"], "sc": ["cry_kao"]},
    {"id": "kao_stare", "glyph": "(눈_눈)", "en": "disapprove stare kaomoji", "zh": "盯颜文字", "en_kw": ["stare", "doubt", "look", "kaomoji"], "zh_kw": ["盯", "无语", "嫌弃", "暗中观察", "颜文字"], "sc": ["stare_kao"]},
    {"id": "kao_fight", "glyph": "(๑•̀ㅂ•́)و✧", "en": "fighting cheer kaomoji", "zh": "加油颜文字", "en_kw": ["fight", "cheer", "ganbare", "kaomoji"], "zh_kw": ["加油", "冲鸭", "打气", "干劲", "颜文字"], "sc": ["fight_kao"]},
    {"id": "kao_happy", "glyph": "ヾ(≧▽≦*)o", "en": "excited happy kaomoji", "zh": "开心颜文字", "en_kw": ["happy", "excited", "yay", "kaomoji"], "zh_kw": ["开心", "高兴", "耶", "兴奋", "颜文字"], "sc": ["happy_kao"]},
    {"id": "kao_shy", "glyph": "(*/ω＼*)", "en": "shy blush kaomoji", "zh": "害羞捂脸颜文字", "en_kw": ["shy", "blush", "embarrassed", "kaomoji"], "zh_kw": ["害羞", "捂脸", "不好意思", "颜文字"], "sc": ["shy_kao"]},
    {"id": "kao_sweat", "glyph": "(￣▽￣)\"", "en": "awkward sweat kaomoji", "zh": "尴尬流汗颜文字", "en_kw": ["sweat", "awkward", "smile", "kaomoji"], "zh_kw": ["尴尬", "流汗", "苦笑", "颜文字"], "sc": ["sweat_kao"]},
    {"id": "kao_cat", "glyph": "(=^･ω･^=)", "en": "cat face kaomoji", "zh": "猫咪颜文字", "en_kw": ["cat", "meow", "cute", "kaomoji"], "zh_kw": ["猫", "喵", "可爱", "颜文字"], "sc": ["cat_kao"]},
    {"id": "kao_shock", "glyph": "Σ(っ °Д °;)っ", "en": "shocked kaomoji", "zh": "震惊颜文字", "en_kw": ["shock", "surprised", "omg", "kaomoji"], "zh_kw": ["震惊", "吓死", "吃惊", "颜文字"], "sc": ["shock_kao"]},
    {"id": "kao_orz", "glyph": "orz", "en": "bowing defeat orz", "zh": "跪了 orz", "en_kw": ["orz", "bow", "defeat", "respect", "kaomoji"], "zh_kw": ["跪了", "佩服", "服了", "崩溃", "大佬", "颜文字"], "sc": ["orz"]},
    {"id": "kao_qaq", "glyph": "QAQ", "en": "crying QAQ", "zh": "哭泣 QAQ", "en_kw": ["qaq", "cry", "sad", "kaomoji"], "zh_kw": ["哭", "委屈", "求求", "难过", "颜文字"], "sc": ["qaq"]},
    {"id": "kao_lenny", "glyph": "( ͡° ͜ʖ ͡°)", "en": "lenny face", "zh": "滑稽脸 Lenny", "en_kw": ["lenny", "smirk", "meme", "kaomoji"], "zh_kw": ["滑稽", "坏笑", "懂的都懂", "颜文字"], "sc": ["lenny"]},
]


def fetch_json(url: str):
    req = urllib.request.Request(url, headers={"User-Agent": "sean-toolbox-emoji-gen/1.0"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def normalize_shortcodes(raw) -> list[str]:
    if raw is None:
        return []
    if isinstance(raw, str):
        return [raw]
    if isinstance(raw, list):
        return [str(x) for x in raw if x]
    return []


def dedupe_preserve(items: list[str]) -> list[str]:
    seen = set()
    out = []
    for item in items:
        s = item.strip()
        if not s:
            continue
        key = s.lower()
        if key not in seen:
            seen.add(key)
            out.append(s)
    return out


def is_cjk(ch: str) -> bool:
    code = ord(ch)
    return 0x4E00 <= code <= 0x9FFF


def build_pinyin_table(extra_chars: set[str]) -> dict[str, str]:
    # Cover GB2312 / common modern Chinese characters (0x4E00..0x9FA5 filtered by
    # characters that pypinyin actually knows AND are either in catalog or common
    # frequency range). In fact, storing all ~20,900 CJK unified ideographs that
    # have a pinyin reading gzips to only ~38 KB! That guarantees every Chinese
    # custom alias works accurately with zero missing characters.
    table: dict[str, str] = {}
    chars = set(extra_chars)
    for code in range(0x4E00, 0x9FA6):
        chars.add(chr(code))
    for ch in sorted(chars):
        if not is_cjk(ch):
            continue
        res = pinyin(ch, style=Style.NORMAL, heteronym=False, errors="ignore")
        if res and res[0] and res[0][0]:
            py = res[0][0].lower().replace("ü", "v")
            if py.isalpha():
                table[ch] = py
    return table


def main() -> int:
    print("Fetching Emojibase datasets...")
    en_data = fetch_json(SOURCES["en"])
    zh_data = fetch_json(SOURCES["zh"])
    gh_sc = fetch_json(SOURCES["github"])
    eb_sc = fetch_json(SOURCES["emojibase"])

    zh_by_hex = {e["hexcode"]: e for e in zh_data}

    catalog = []
    seen_ids = set()
    cjk_chars: set[str] = set()

    for entry in en_data:
        group = entry.get("group")
        if group not in GROUP_MAP:
            continue
        hexcode = entry["hexcode"]
        cat = GROUP_MAP[group]
        glyph = entry["unicode"]
        en_name = entry.get("label", "").strip()
        en_tags = [str(t) for t in entry.get("tags", [])]

        zh_entry = zh_by_hex.get(hexcode, {})
        zh_name = zh_entry.get("label", "").strip() or en_name
        zh_tags = [str(t) for t in zh_entry.get("tags", [])]

        # Shortcodes: GitHub first (most familiar to developers), then Emojibase
        shortcodes = dedupe_preserve(
            normalize_shortcodes(gh_sc.get(hexcode))
            + normalize_shortcodes(eb_sc.get(hexcode))
        )

        # Curated aliases (Chinese colloquial/memes + Gitmoji/dev terms)
        base_hex = hexcode.replace("-FE0F", "")
        curated = dedupe_preserve(
            CURATED_ALIASES.get(hexcode, []) + CURATED_ALIASES.get(base_hex, [])
        )

        # Single skin-tone variants (5 Fitzpatrick tones in order 1F3FB..1F3FF).
        # Skip multi-skin-tone dual-person combinations (more than 5 variants).
        skins: list[str] = []
        raw_skins = entry.get("skins") or []
        if len(raw_skins) == 5:
            skins = [s["unicode"] for s in raw_skins]
        elif len(raw_skins) > 5:
            # For multi-person emojis, pick the 5 uniform skin-tone entries
            # (where the same tone modifier appears for every person).
            tones = ["1F3FB", "1F3FC", "1F3FD", "1F3FE", "1F3FF"]
            uniform = []
            for tone in tones:
                other_tones = [t for t in tones if t != tone]
                match = next(
                    (
                        s["unicode"]
                        for s in raw_skins
                        if tone in s["hexcode"]
                        and not any(ot in s["hexcode"] for ot in other_tones)
                    ),
                    None,
                )
                if match:
                    uniform.append(match)
            if len(uniform) == 5:
                skins = uniform

        item_id = hexcode.lower()
        if item_id in seen_ids:
            continue
        seen_ids.add(item_id)

        item = {
            "id": item_id,
            "g": glyph,
            "c": cat,
            "en": en_name,
            "zh": zh_name,
        }
        en_kw = dedupe_preserve(en_tags)
        zh_kw = dedupe_preserve(zh_tags)
        if en_kw:
            item["ek"] = en_kw
        if zh_kw:
            item["zk"] = zh_kw
        if shortcodes:
            item["sc"] = shortcodes
        if curated:
            item["al"] = curated
        if skins:
            item["sk"] = skins
        catalog.append(item)

        for text in [zh_name, *zh_kw, *curated]:
            for ch in text:
                if is_cjk(ch):
                    cjk_chars.add(ch)

    for extra in CURATED_EXTRAS:
        item = {
            "id": extra["id"],
            "g": extra["glyph"],
            "c": EXTRA_CATEGORY,
            "en": extra["en"],
            "zh": extra["zh"],
            "ek": dedupe_preserve(extra["en_kw"]),
            "zk": dedupe_preserve(extra["zh_kw"]),
            "sc": dedupe_preserve(extra["sc"]),
            "ex": True,
        }
        catalog.append(item)
        for text in [extra["zh"], *extra["zh_kw"]]:
            for ch in text:
                if is_cjk(ch):
                    cjk_chars.add(ch)

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    catalog_path = OUT_DIR / "catalog.json.gz"
    catalog_bytes = json.dumps(catalog, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    catalog_path.write_bytes(gzip.compress(catalog_bytes, compresslevel=9, mtime=0))

    print("Building Hanzi -> pinyin table...")
    pinyin_table = build_pinyin_table(cjk_chars)
    pinyin_path = OUT_DIR / "pinyin.json.gz"
    pinyin_bytes = json.dumps(pinyin_table, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    pinyin_path.write_bytes(gzip.compress(pinyin_bytes, compresslevel=9, mtime=0))

    print(
        f"Wrote {len(catalog)} catalog items ({len(catalog_bytes):,} B raw -> {catalog_path.stat().st_size:,} B gz)"
    )
    print(
        f"Wrote {len(pinyin_table)} pinyin entries ({len(pinyin_bytes):,} B raw -> {pinyin_path.stat().st_size:,} B gz)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
