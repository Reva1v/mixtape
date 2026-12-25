//! What a room says, in the language of the app.

use mixtape_core::{tr, trf};
use mixtape_room::deck::Note;
use mixtape_room::guest::End;
use mixtape_room::invite::InviteError;
use mixtape_room::wire::Refusal;
use mixtape_room_link::LinkError;

pub fn note(n: &Note) -> String {
    match n {
        Note::Knock(who) => trf!("{who} wants to join the room", "{who} хоче увійти до кімнати", "{who} хочет войти в комнату"),
        Note::Joined(who) => trf!("{who} is in the room", "{who} у кімнаті", "{who} в комнате"),
        Note::Left(who) => trf!("{who} is no longer in the room", "{who} більше не в кімнаті", "{who} больше не в комнате"),
        Note::Paused(who) => trf!("{who}: pause", "{who}: пауза", "{who}: пауза"),
        Note::Resumed(who) => trf!("{who}: play", "{who}: відтворення", "{who}: воспроизведение"),
        Note::Moved(who) => trf!("{who}: another place in the track", "{who}: інше місце треку", "{who}: другое место трека"),
        Note::Skipped(who) => trf!("{who}: next track", "{who}: наступний трек", "{who}: следующий трек"),
        Note::Picked(who) => trf!("{who}: another track", "{who}: інший трек", "{who}: другой трек"),
        Note::Added(who, n) => {
            let tracks = mixtape_core::l10n::tracks_word(*n);
            trf!("{who}: {tracks} added to the queue", "{who}: у чергу додано {tracks}", "{who}: в очередь добавлено {tracks}")
        }
        Note::HostOnly => tr("Only the host controls this room", "У цій кімнаті керує лише господар", "В этой комнате управляет только хозяин").into(),
        Note::NotHere => tr("Not available in a room", "Недоступно в кімнаті", "Недоступно в комнате").into(),
        Note::QueueFull => tr("The room's queue is full", "Черга кімнати заповнена", "Очередь комнаты заполнена").into(),
    }
}

pub fn end(e: End) -> String {
    match e {
        End::Ended => tr("The room is closed", "Кімнату закрито", "Комната закрыта"),
        End::Removed => tr("The host removed you from the room", "Господар видалив вас із кімнати", "Хозяин убрал вас из комнаты"),
        End::NoAnswer => tr("The host didn't answer", "Господар не відповів", "Хозяин не ответил"),
        End::Lost => tr("The connection to the room was lost", "Зв'язок із кімнатою втрачено", "Связь с комнатой потеряна"),
        End::Refused(Refusal::Full) => tr("The room is full", "У кімнаті немає місць", "В комнате нет мест"),
        End::Refused(Refusal::Version) => tr(
            "Your versions of Mixtape don't match: update both",
            "Версії Mixtape не підходять одна одній: оновіть обидві",
            "Версии Mixtape не подходят друг другу: обновите обе",
        ),
        End::Refused(Refusal::Removed) => tr("The host didn't let you in", "Господар вас не впустив", "Хозяин вас не впустил"),
        End::Refused(_) => tr("The invitation doesn't fit this room", "Запрошення не підходить до цієї кімнати", "Приглашение не подходит к этой комнате"),
    }
    .into()
}

pub fn busy() -> String {
    tr("Finish the game first", "Спочатку завершіть гру", "Сначала закончите игру").into()
}

pub fn invite(e: InviteError) -> &'static str {
    match e {
        InviteError::NotInvitation => tr("There is no invitation in this text", "У цьому тексті немає запрошення", "В этом тексте нет приглашения"),
        InviteError::NewerVersion => tr("Update Mixtape to join this room", "Оновіть Mixtape, щоб увійти до цієї кімнати", "Обновите Mixtape, чтобы войти в эту комнату"),
        _ => tr(
            "The invitation is damaged, copy all of it",
            "Запрошення пошкоджене, скопіюйте його повністю",
            "Приглашение повреждено, скопируйте его целиком",
        ),
    }
}

/// For the log, without addresses.
pub fn kind(e: &LinkError) -> &'static str {
    match e {
        LinkError::Start(_) => "no endpoint",
        LinkError::NoRelay => "no relay",
        LinkError::BadAddress => "bad address",
        LinkError::Unreachable(_) => "not reached",
        LinkError::Closed(_) => "closed",
        LinkError::TooLarge(_) => "too large",
    }
}

pub fn link(e: &LinkError) -> &'static str {
    match e {
        LinkError::Start(_) | LinkError::NoRelay => tr(
            "Rooms are unavailable now, check the internet",
            "Кімнати зараз недоступні, перевірте інтернет",
            "Комнаты сейчас недоступны, проверьте интернет",
        ),
        _ => tr(
            "Couldn't connect. Check that the room is still open, or try another network",
            "Не вдалося з'єднатися. Перевірте, чи кімната ще відкрита, або спробуйте іншу мережу",
            "Не удалось соединиться. Проверьте, что комната ещё открыта, или попробуйте другую сеть",
        ),
    }
}

/// The message to copy.
pub fn invitation(link: &str) -> String {
    trf!(
        "Shall we listen together in Mixtape?\n{link}\nCopy this whole message and press «Join a room» in Mixtape.",
        "Послухаємо разом у Mixtape?\n{link}\nСкопіюй усе це повідомлення й натисни в Mixtape «Увійти в кімнату».",
        "Послушаем вместе в Mixtape?\n{link}\nСкопируй всё это сообщение и нажми в Mixtape «Войти в комнату».",
    )
}
