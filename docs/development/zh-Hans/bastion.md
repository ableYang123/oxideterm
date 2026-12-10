# 堡垒机支持

[English](../bastion.md)

堡垒机替其他 SSH 目标转发连接。本应用不做隧道转发：SSH 握手终结在堡垒机自身，堡垒机在自己的终端上询问目标账号，目标会话随后运行在那个堡垒机会话里。

本文记录实测得到的协议、数据模型、两种会话模式，以及塑造了所有堡垒机代码路径的单会话限制。

## 找到所有者

| 改动 | 起点 |
| --- | --- |
| 堡垒机档案、登录串拼接、连接模式 | [连接模型](../../../crates/oxideterm-connections/src/store/types.rs)（`BastionProfile`、`BastionConnectionMode`、`BastionCharset`、`bastion_login_string`）· [档案存储](../../../crates/oxideterm-connections/src/store/bastion.rs) |
| 终端提示应答 | [Shell 登录自动化](../../../crates/oxideterm-ssh/src/transport/shell_login.rs)· [传输接线](../../../crates/oxideterm-ssh/src/transport/client.rs) |
| 文件传输握手 | [SFTP 堡垒机握手](../../../crates/oxideterm-sftp/src/bastion.rs)· [会话打开](../../../crates/oxideterm-sftp/src/session/basic.rs) |
| 已保存连接与表单两条路径的配置组装 | [已保存连接](../../../crates/oxideterm-session-adapter/src/ssh.rs)· [连接表单](../../../crates/oxideterm-gpui-connections/src/conversion.rs) |
| 堡垒机设置页 | [堡垒机设置页](../../../crates/oxideterm-gpui-settings-view/src/bastion_page.rs) |
| 单会话限制的落实 | [连接注册表](../../../crates/oxideterm-ssh/src/connection_registry.rs)· [SFTP 后端](../../../crates/oxideterm-gpui-app/src/workspace/sftp.rs) |

## 登录串指明资源

选了堡垒机的连接在地址栏里存的是**资源 id**，不是主机名。应用拼出堡垒机期望的登录串，并把它当作 SSH 账号发出去：

```
{账号}#{字符集}#{资源 id}#{SSH|SFTP}#
```

例如堡垒机账号 `BASTION_ACCOUNT`、字符集 `UTF-8`、资源 `477` 拼出
`BASTION_ACCOUNT#UTF-8#477#SSH#`。第一段是堡垒机自己的账号名，它单独使用时
也被堡垒机接受；账号和字符集放在堡垒机档案上，所以接入新设备不需要改代码。

堡垒机档案上只有**一个**账号字段。早期版本把同一个值写了两次，一次叫
`username`，一次叫 `login_prefix`，并且各作各用；这两个名字现在都能解析到
`BastionProfile::account` 这一个字段，因此旧的存储文件无需改写即可继续使用。

[`store/types.rs`](../../../crates/oxideterm-connections/src/store/types.rs)里的
`bastion_login_string` 是唯一拼装登录串的地方。它是纯函数，因此各种组合都很容易测：直达或菜单模式、SSH 或 SFTP、UTF-8 或 GBK。

资源 id 不能直接拼进路径。堡垒机的目录名带主机名和中文备注，必须在运行时按 `[<id>]` 前缀匹配出目录。

## 两种模式

`BastionConnectionMode::Direct` 发送完整登录串直达目标。`BastionConnectionMode::Menu`
只发堡垒机账号，堡垒机随即显示自己的选择列表，由用户挑目标。菜单模式不装配应答器
—— 堡垒机什么都不问，也就没什么可答的。

```
[1] > Start New Selection.(UTF-8 character)
[2] > Start New Selection.(GBK character)

History sessions:
[3] < <target-host>       root  SSH  UTF-8

[q] < Quit.

Choice:
```

## 终端交互有两个口令阶段

堡垒机用自己的凭据完成 SSH 握手，然后在终端上以普通输出的形式询问目标账号：

```
Login: root                       → 目标账号
Password:                         → 堡垒机口令
Prepare to login to the target device, Please wait a second.
Password:                         → 目标口令
```

第一个口令用于在堡垒机自己的门户校验账号，第二个才连到目标设备。因此
`ShellLoginCredentials` 同时携带两个密，应答器对账号只答一次，对口令的应答
次数有上限，被拒的密不会被反复重发。

有些设备在两个阶段之间会问是否要记住口令，并且**等待回答**后才打开目标会话：

```
Login: root                       → 目标账号
Password:                         → 堡垒机口令
Remember password?[Y/n] n         → 拒绝
Prepare to login to the target device, Please wait a second.
Password:                         → 目标口令
```

应答器对这个问题一律回答「n」，这样密不会留在设备的缓存里，下次会话仍然走
完整流程。

因此堡垒机档案上的「密码」字段存的是**堡垒机自己的**密，目标设备的口令仍然
放在目标连接上。目标账号和目标口令都不存放在档案里。

文件传输握手则不同：那里的口令占位符要填的是**目标**口令，不是堡垒机口令。
用堡垒机口令去重命名那个占位符会失败，所以传输路径读的是目标连接的密，终端
路径读的才是档案上的密。

应答器在字节抵达终端之前就观察通道输出，因此键入口令不会进入本地缓冲、会话
录制或日志。

堡垒机只接受 `keyboard-interactive` 认证，`password` 会被拒。传输层本来就从
`password` 回退到 `keyboard-interactive`，所以口令型档案可以直接用。

## 文件传输握手会重绑会话

在堡垒机上打开 SFTP 子系统，看到的是堡垒机自己的虚拟目录树，不是目标机的：

```
/                        → ["NSFLogin"]
/root                    → ["UTF-8", "GBK"]
/root/UTF-8              → ["[477] <target-host> (target-1)", "[628] <other-target> (target-2)", ...]
/root/UTF-8/[477] .../SFTP → ["rename this file for username", "rename this file for password", "login"]
```

握手把两个占位文件重命名为目标账号和目标口令，然后列 `login` 目录。
**列这个目录就是重绑动作**：此后 `/root` 提供目标机的真实文件系统。

```
1. rename "rename this file for username" → <目标账号>
2. rename "rename this file for password" → <目标口令>
3. list <target_dir>/login                 ← 重绑在这里发生
4. 轮询直到 /root 提供目标机的家目录
```

重绑是异步的，所以握手靠轮询确认，而不是假定切换已经完成。握手失败必须报错；
把堡垒机的虚拟目录树当成目标机的文件系统来提供，是静默的数据损坏。

写入要走 `create()`、`write_all()`、`sync_all()` 和 `close()`。不带句柄的裸
`write()` 会报 `No such file`。

## 每个已认证连接只允许一个会话

堡垒机**同一时刻只允许一个会话**。同一条连接上的第二条通道会被
拒绝，堡垒机打印自己的拒绝文案：

```
Authentication failed
Error Occurs in User's Environment.
Session Closed!
```

这些字符串在仓库、11 个语言包、任何依赖里都搜不到 —— 它们是堡垒机自己的输出。
而且它们出现在 `Login:` 提示**之前**，说明会话是在认证之后被拒的，不是应答器
的问题。

应用里有两条路径会在可见终端之后另开通道，堡垒机连接必须把两者都隔开。

**环境探测。** 连接注册表会在可见终端就绪后启动远端环境探测任务，而该探测会
再开一条 shell 通道执行命令。在堡垒机连接上，探测占掉了唯一的名额，于是被拒
的反而是终端通道。直连不会启动探测 —— 这正是实机测试通过而界面失败的原因。

`SshConfig::is_bastion` 标记这条传输，注册表见到它就跳过探测：

```rust
/// True when the transport terminates on a bastion appliance rather than on
/// the target itself.
///
/// Such an appliance grants a single session per authenticated connection,
/// so the connection must not open additional channels behind the visible
/// terminal.
#[serde(skip)]
pub is_bastion: bool,
```

**文件管理器。** 终端占住会话后，传输通道会被拒绝，报
`SFTP subsystem not available: sender dropped`。变量是会话数量，不是登录串：

| 场景 | 登录串 | 会话数 | 结果 |
| --- | --- | --- | --- |
| A | `#SFTP#` | 仅 SFTP | 正常 |
| B | `#SSH#` | 终端 + SFTP | 被拒 |
| C | `#SSH#` | 仅 SFTP | 正常 |
| D | `#SFTP#` | 终端 + SFTP | 被拒 |

所以堡垒机节点的浏览与传输都走**专用连接**，那条连接有自己的会话名额。应用里
本来就有这套机制（`SshChannelStrategy::DedicatedPerConsumer`），
`SftpRemoteBackend::node_is_bastion` 把堡垒机节点引到它上面。

代价是每次打开文件管理器多一次 SSH 握手。

堡垒机释放已结束的会话也需要一点时间，所以紧接在另一个连接之后建立的连接
仍可能被拒。实机测试因此必须串行执行，并在两个之间留出间隔。

## 凭据留在钥匙串里

存储文件只保留钥匙串引用。堡垒机密钥在连接时从操作系统钥匙串解析，目标口令
仍是目标连接自己的密。`BastionProfile::plaintext_password` 是仅运行期的交接
通道（`skip_serializing`），供已经持有密的调用方使用，避免重复取一次凭据。

走堡垒机的连接需要目标口令**在连接时**就能拿到，而不只是启动时，因为堡垒机
是在终端上询问目标账号的。因此连接表单会把该口令存进钥匙串，即使用户没有勾选
「保存口令」；同时启动流程不再另外携带它，保证这个密只有一个归属。

没有目标口令的连接一旦连到堡垒机，就没有东西可以回答设备的提问。它必须在
拨号之前就停止：否则堡垒机会打印自己的拒绝文案，看起来像功能坏了，而不像
是缺了一个凭据。

两个密都用 `Zeroizing`。SFTP 握手里重命名用的目标名含口令，所以口令不得进入
任何日志行、诊断导出或审计记录。

## 堡垒机密钥缺失时必须停止连接

握手终结在堡垒机上，所以堡垒机密钥缺失后继续拨号就会直连目标、绕过堡垒机。
`bastion_endpoint_from_saved_connection` 返回 `Result`；档案缺失或密钥缺失都
让物化过程停止，而不是回退。表单路径把同样的情况报成用户可见的错误。

## 验证

实机测试需要可达的堡垒机，保持 `#[ignore]`：

```bash
cargo test -p oxideterm-ssh --test bastion_live -- --ignored
cargo test -p oxideterm-ssh --test bastion_sftp_live -- --ignored
cargo test -p oxideterm-session-adapter --test bastion_app_path -- --ignored
```

`bastion_app_path.rs` 走应用自身的路径 —— 已保存连接产出配置，注册表持有传输
—— 覆盖终端、文件传输，以及终端占用会话时的文件传输。关掉 `is_bastion` 判定
它就会复现堡垒机的拒绝文案，这正是它确实覆盖该故障的证明。

其余检查都是常规项：

```bash
cargo test -p oxideterm-ssh --lib
cargo test -p oxideterm-session-adapter --lib
cargo check --workspace
python scripts/quality/audit_i18n.py
python scripts/quality/audit_tests.py
cargo fmt --all -- --check
```

## 已知限制

- 堡垒机连接拿不到远端环境信息，因此依赖远端环境的界面元素对这些连接不可用。
- 文件通道需要自己的连接，所以打开文件管理器会多一次 SSH 握手。
- SFTP 握手只在主 SFTP 通道上执行。目录批量传输的兄弟通道复用已切换的会话状态。
- 重命名目标含口令，必须留在所有日志和诊断路径之外。
