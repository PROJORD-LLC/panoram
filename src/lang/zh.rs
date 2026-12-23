//! Mandarin, in simplified characters (Whisper writes either; Kokoro's Mandarin voices learned
//! mainland pronunciation). Written without spaces: phrases are matched on the whole utterance.

use super::Language;

pub static LANG: Language = Language {
    code: "zh",
    whisper: "zh",
    english_name: "Mandarin Chinese",
    own_name: "中文",
    names: &["chinese", "mandarin", "mandarin chinese", "中文", "汉语", "漢語", "普通话", "普通話", "华语", "chino", "mandarín", "chinois", "cinese", "chinês", "mandarim", "चीनी", "中国語"],
    locales: &["zh"],
    spaced: false,
    voices: &["zf_xiaoxiao", "zm_yunxi"],
    hint: "打开Chrome。点击搜索栏，输入YouTube，然后按回车。往下滚动。停。切换到Spotify。再多一点。关掉这个标签页。",
    filler: &["嘿", "喂", "帕诺", "pano", "请", "麻烦", "吧", "啊", "呀", "现在", "你", "一下", "好吗", "那个"],
    phrases: &[
        ("停", "stop"), ("停下", "stop"), ("停下来", "stop"), ("停止", "stop"), ("等等", "stop"), ("等一下", "stop"), ("别", "stop"), ("取消", "stop"),
        ("算了", "stop"), ("不要了", "stop"), ("住手", "stop"), ("暂停", "stop"),
        ("关掉自己", "turn off"), ("关闭程序", "turn off"), ("别听了", "turn off"), ("退出", "turn off"), ("关机", "turn off"),
        ("去睡觉", "go to sleep"), ("睡觉", "go to sleep"), ("睡吧", "go to sleep"), ("休眠", "go to sleep"), ("休息", "go to sleep"),
        ("安静", "turn off voice"), ("闭嘴", "turn off voice"), ("别说话", "turn off voice"), ("不要说话", "turn off voice"), ("关掉声音", "turn off voice"), ("静音", "turn off voice"),
        ("说出来", "turn on voice"), ("打开声音", "turn on voice"), ("用声音回答", "turn on voice"), ("跟我说话", "turn on voice"),
        ("清除", "clear"), ("清掉", "clear"), ("删掉消息", "clear"), ("关掉消息", "clear"), ("隐藏消息", "clear"), ("把它关掉", "clear"),
        ("你挡住了", "you're in the way"), ("挡住了", "you're in the way"), ("让开", "you're in the way"), ("走开", "you're in the way"),
        ("是", "yes"), ("是的", "yes"), ("对", "yes"), ("好", "yes"), ("好的", "yes"), ("可以", "yes"), ("行", "yes"), ("没问题", "yes"),
        ("确认", "yes"), ("去做吧", "go ahead"), ("继续", "go ahead"), ("当然", "yes"), ("嗯", "yes"),
        ("不", "no"), ("不要", "no"), ("不用", "no"), ("不行", "no"), ("不用了", "no"),
    ],
    no_words: &["不", "别", "取消", "等等", "但是"],
    switch_words: &["说", "讲", "用", "语言", "切换", "换成", "回答"],
    moves: &[
        ("左", "left"), ("右", "right"), ("上", "top"), ("下", "bottom"), ("中间", "middle"), ("中央", "middle"), ("一点", "a little"), ("一点点", "a little"),
        ("移到", "move"), ("移动到", "move"), ("移动", "move"), ("挪到", "move"), ("去", "move"), ("往", "move"), ("回到", "back"), ("回去", "back"), ("原来的位置", "back"),
        ("边", ""), ("面", ""), ("角", ""), ("屏幕", ""), ("的", ""), ("移", ""),
    ],
    verbs: &["打开", "关闭", "关掉", "点击", "按", "输入", "搜索", "滚动", "播放", "暂停", "复制", "粘贴", "保存", "发送", "切换到", "最小化", "选择", "刷新"],
    offer_yes: &["shi", "shir", "dui", "duh way", "hao", "hao de", "ke yi", "hang"],
    verbs_last: false,
    topic_stops: &["给", "和", "然后", "在", "的", "到", "跟", "关于", "吧", "吗"],
    rude: &["操", "肏", "他妈", "妈的", "傻逼", "屌", "婊子", "色情", "性爱", "裸", "杀", "毒品", "鸡巴"],
    text: include_str!("text/zh.tsv"),
};
