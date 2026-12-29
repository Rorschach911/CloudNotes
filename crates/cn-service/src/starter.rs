use super::AppCoreService;
use cn_core::{AppResult, KeyMode};
use cn_storage::starter::StarterPage;

const GUIDES: &[StarterPage] = &[
    StarterPage {
        title: "欢迎使用 CloudNotes",
        icon: "📓",
        sections: &[
            ("用一分钟记下第一条想法", "新建一篇笔记，把标题改成「周末计划」。在正文里写下想去的地方，按回车另起一行。每一段都可以单独编辑。"),
            ("把灵感变成待办", "在空行输入 /，从菜单里选择「待办清单」，写一项「查好乘车路线」。完成后点一下方框。再插入一个小标题，把交通和住宿分开。"),
            ("找到刚才记下的内容", "打开搜索，输入「乘车路线」。点击结果回到原文。经常使用的页面可以加入收藏，相关笔记可以放进同一个文件夹。"),
            ("把这里当作练习页", "这几篇教程和你自己写的笔记一样，可以改名、移动或删除。删除后可在回收站找回，彻底删除后不会在下次登录时重新生成。"),
        ],
    },
    StarterPage {
        title: "把笔记串起来 · 双链、图片和附件",
        icon: "🔗",
        sections: &[
            ("给读书笔记加一条双链", "先新建一页「阅读清单」，再打开一篇读书笔记并输入 [[。从候选项中选中「阅读清单」，就能直接跳过去。用双链连接主题相同、位置不同的笔记，修改原文时只需维护一份。"),
            ("让图片出现在合适的位置", "在正文空行输入 /，选择「图片」并上传截图，方便边看边写。若只想保留原文件，在菜单中选择「文件附件」并上传图片，页面里会出现一张附件卡片。"),
            ("视频文件和视频链接", "本机视频通过附件上传。想在正文中播放已有的在线视频，请在 / 菜单里选择「视频链接」，粘贴视频直链或支持的哔哩哔哩、YouTube、Vimeo 链接。播放需要能够访问来源网站。"),
            ("给未来的自己留线索", "在附件旁边写一句说明，例如「秋季书展现场，第二场分享」。以后搜索「书展」就能找到这页，无需记住照片的文件名。"),
        ],
    },
    StarterPage {
        title: "跨设备使用 · 连接服务器与保护笔记",
        icon: "🔐",
        sections: &[
            ("先确认笔记存在哪里", "安装版启动时可选「本地使用」或「连接服务器」。本地保险库可以离线打开。服务器笔记需联网访问。两处内容独立保存，切换模式不会自动搬运笔记。网页版直接使用当前网站的服务器。"),
            ("在另一台设备上继续写", "在安装版选择「连接服务器」，填入管理员提供的完整地址和端口，点击「测试连接」，再点「前往登录」。也可以直接用浏览器打开同一地址。使用相同服务器账号，并解锁同一个工作区。"),
            ("遇到登录或连接问题", "私有地址通常需要先连上对应的局域网或 VPN。检查地址中的协议和端口。使用公网域名时请选 HTTPS。登录时填写图片中两个数字相加的结果，启用二次认证后还需输入验证器当前的动态码。"),
            ("分开保管登录凭据和恢复词", "登录服务器后直接进入笔记，手动锁定或超时后用 6 位 PIN 解锁。本地模式只用 PIN。把 24 个恢复词按顺序离线保管，别把唯一副本存在保险库里。恢复词不能还原已经丢失的数据文件，请另行保留备份。"),
        ],
    },
];

impl AppCoreService {
    /// Never seed the active workspace by accident. A user can have switched to
    /// another workspace (including one with an independent password).
    pub(super) fn install_guides(&self, new_account: bool) -> AppResult<()> {
        let Some(default) = self.registry.read().list().first().cloned() else {
            return Ok(());
        };
        if default.key_mode != KeyMode::SharedMaster
            || !self
                .registry
                .read()
                .vault_db_path(&default.workspace_id)?
                .is_file()
        {
            return Ok(());
        }
        let (db, _, _) = self.get_or_open_db(&default.workspace_id)?;
        // Earlier releases already created a welcome note. Its title, text and
        // deletion state belong to the user and are never used as the receipt.
        let guides = if new_account { GUIDES } else { &GUIDES[1..] };
        db.install_starter_pages(guides, &self.hlc_clock)
    }

    pub(super) fn after_unlock(&self) {
        // A temporary write failure must not prevent access to the vault.
        // Without a committed receipt, the next unlock retries the installation.
        let _ = self.install_guides(false);
        let _ = self.drain_blind_captures_into_active_workspace();
    }
}
