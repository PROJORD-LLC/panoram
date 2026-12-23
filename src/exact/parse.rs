//! Each language's ways of asking for an exact answer, as whole-sentence patterns with slots:
//! a pattern counts only when it matches the whole sentence and every slot reads ("Tokyo" is a
//! place, "5 minutes" a length of time). Anything else isn't one of these, and goes to the AI.

use super::{dates, math, num, units, zones, Ask};
use regex::Regex;
use std::sync::OnceLock;
use std::time::Duration;

/// What a pattern asks for, and which slots it has.
#[derive(Clone, Copy, Debug)]
enum K {
    Time,
    Date,
    Weekday,
    Year,
    Month,
    /// Slot `p`: a place.
    TimeIn,
    /// Slot `d`: a day or time.
    Until,
    Since,
    /// Slot `e`: a sum.
    Calc,
    /// Slots `a` (the percentage) and `b` (what it's of), for languages that say them the
    /// other way round ("80の15パーセント").
    PercentOf,
    /// Slots `a` and `b`: what percent `a` is of `b`.
    PercentWhat,
    /// Slots `p` (percent) and `m` (the amount).
    Tip,
    /// Slots `q` (number and unit) and `u` (the unit wanted).
    Convert,
    /// Slot `t`: how long.
    TimerSet,
    /// "How long is left on the timer".
    TimerLeft,
    /// "How long is left": about a timer only while one runs.
    TimerLeftBare,
    TimerCancel,
    /// Slot `a`: the alarm's time, day, repeat and label (clock/parse.rs).
    AlarmSet,
    AlarmList,
    AlarmCancel,
    Battery,
    Charging,
    /// Slot `x`: "and in Tokyo?", "and in feet?" after an exact answer.
    Follow,
}

fn rules(code: &str) -> &'static [(&'static str, K)] {
    use K::*;
    match code {
        "en" => &[
            (r"^(?:(?:set|make|create|add|put|schedule|give) (?:me |up )?(?:an? |the |my |another )?alarm|alarm|wake me(?: up)?|get me up)(?P<a>(?: .+)?)$", AlarmSet),
            (r"^(?:(?:what|which) alarms (?:do i have|have i got|are (?:there|set|on))|(?:list|show|read)(?: me)? (?:my |the |all |all my )?(?:alarms|alarms and timers|timers and alarms|timers)|(?:my|the) alarms|what(?:'s| is) (?:my |the )?next alarm|when(?:'s| is) my (?:next )?alarm|do i have (?:an? |any )?alarms?(?: set)?|what timers (?:do i have|are running))$", AlarmList),
            (r"^(?:cancel|delete|remove|clear|get rid of)(?: the| my| that| this| all| all the| all my)? (?:alarm|alarms)$", AlarmCancel),
            (r"^(?:what(?:'s| is) the time|what time is it|what time(?:'s| is) it|the time|time|(?:what(?:'s| is) )?the current time|current time|got the time|do you have the time)(?: now| right now| here)?$", Time),
            (r"^(?:what(?:'s| is) (?:the date|today's date|the date today|today)|what date is it|what(?:'s| is) the date today|today's date|the date|date)(?: today)?$", Date),
            (r"^(?:what day (?:of the week )?is (?:it|today)(?: today)?|what(?:'s| is) the day(?: today)?|what day is it|what weekday is it|what day of the week is it)$", Weekday),
            (r"^what year is it(?: now)?$", Year),
            (r"^what month is it(?: now)?$", Month),
            (r"^(?:what(?:'s| is) the (?:current |local )?time|what time is it|what time(?:'s| is) it|the time|(?:current |local )?time)(?: right now| now)? in (?P<p>.+?)(?: right now| now)?$", TimeIn),
            (r"^what time is it (?:right now |now )?in (?P<p>.+)$", TimeIn),
            (r"^what(?:'s| is) the time (?:right now |now )?in (?P<p>.+)$", TimeIn),
            (r"^how many (?:days|sleeps) (?:are there |are left |is it |left |do we have |have we got )?(?:until|till|til|to|before|'til) (?P<d>.+?)(?: is| are)?$", Until),
            (r"^how (?:long|many days) (?:is it |is there |do we have |have we got |is left |left )?(?:until|till|til|to|before|'til) (?P<d>.+)$", Until),
            (r"^how many days (?:has it been |have passed |is it |has it been |ago was |)since (?P<d>.+)$", Since),
            (r"^how (?:long|many days) (?:has it been |is it |)since (?P<d>.+)$", Since),
            (r"^how (?:long|many days) ago was (?P<d>.+)$", Since),
            (r"^what percent(?:age)? of (?P<b>.+?) is (?P<a>.+)$", PercentWhat),
            (r"^what percent(?:age)? is (?P<a>.+?) of (?P<b>.+)$", PercentWhat),
            (r"^(?P<a>.+?) is what percent(?:age)? of (?P<b>.+)$", PercentWhat),
            (r"^(?:(?:what(?:'s| is)|how much is|calculate|work out) )?(?:an? |the )?(?P<p>.+?)(?: percent| per cent|%)? tip (?:on|for) (?:an? |the )?(?P<m>.+?)(?: bill| check| meal| tab)?$", Tip),
            (r"^(?:(?:what(?:'s| is)|how much is|calculate|work out) )?(?:an? |the )?tip (?:on|for) (?:an? |the )?(?P<m>.+?)(?: bill| check| meal| tab)? at (?P<p>.+?)(?: percent| per cent|%)?$", Tip),
            (r"^how much (?:should i|do i|to|would i|is a) tip (?:on|for) (?:an? |the )?(?P<m>.+?)(?: bill| check)? (?:at|with) (?:a )?(?P<p>.+?)(?: percent| per cent|%)?(?: tip)?$", Tip),
            (r"^(?:(?:set|start|make|create|put on|run|begin|give me|get) )(?:me )?(?:a |an |the )?(?:timer|countdown|count down)(?: for| of| on)? (?P<t>.+)$", TimerSet),
            (r"^(?:(?:set|start|make|create|put on|run|begin|give me) )(?:me )?(?:a |an |the )?(?P<t>.+?) (?:timer|countdown)$", TimerSet),
            (r"^(?:a |an )?(?:timer|countdown)(?: for| of)? (?P<t>.+)$", TimerSet),
            (r"^(?:a |an )?(?P<t>.+?) (?:timer|countdown)$", TimerSet),
            (r"^count ?down (?:from |for )?(?P<t>.+)$", TimerSet),
            (r"^(?:remind me|let me know|alert me|ping me|wake me up|wake me) in (?P<t>.+)$", TimerSet),
            (r"^(?:how (?:much time|long)(?: is|'s)? (?:left|remaining|to go)|how much (?:longer|more time)|time left|time remaining|how long left|how's|what's left|check)(?: on| for| in)? (?:the |my |that )?(?:timer|countdown)$", TimerLeft),
            (r"^(?:how long|how much longer|how much time)(?: is| does)? (?:the |my )?(?:timer|countdown)(?: have)?(?: left| got left| to go)?$", TimerLeft),
            (r"^(?:how (?:much time|long)(?: is|'s)? (?:left|remaining|to go)|how much longer|how much time left|time left|how long left|how much time do i have left)$", TimerLeftBare),
            (r"^(?:cancel|stop|delete|remove|clear|end|kill|dismiss|turn off|switch off|get rid of)(?: the| my| that| this| all| all the| all my)? (?:timer|timers|countdown|countdowns)$", TimerCancel),
            (r"^(?:never ?mind|forget) (?:the|my) timer$", TimerCancel),
            (r"^(?:what(?:'s| is) (?:my |the )?battery(?: level| percentage| at| life| status)?|how much battery(?: life)?(?: do i have| have i got| is left| left| remaining| is remaining)?(?: left)?|(?:my |the )?battery(?: level| percentage| status)?|how(?:'s| is) (?:my |the )?battery(?: doing| level)?|how charged (?:is|am) (?:my |the |this )?(?:laptop|computer|battery|i))$", Battery),
            (r"^(?:is (?:my |the |this )?(?:laptop|computer|battery|pc|mac|macbook|device|it) (?:charging|plugged in)|am i (?:charging|plugged in))$", Charging),
            (r"^(?:and|what about|how about|and what about|and how about|and in|and for)(?: in)? (?P<x>.+)$", Follow),
            (r"^in (?P<x>.+)$", Follow),
            (r"^(?:(?:what(?:'s| is)|whats|calculate|compute|how much is|what does|what do|solve) )?(?P<e>.+?)(?: equal| equals| make| makes)?$", Calc),
            (r"^(?:convert |change |turn )?(?:(?:what(?:'s| is)|how (?:much|many|far|long|heavy|big|hot|cold|fast) is) )?(?P<q>.+?) (?:in|to|into|in to|as) (?P<u>.+)$", Convert),
            (r"^how many (?P<u>.+?) (?:are |is )?(?:there )?in (?P<q>.+)$", Convert),
            (r"^(?P<q>.+?) (?:is|are|equals|makes) how many (?P<u>.+)$", Convert),
        ],
        "es" => &[
            (r"^(?:(?:pon(?:me|le)?|programa|crea|activa|configura|agrega|añade) (?:una |la |otra )?alarma|alarma|despi[eé]rtame)(?P<a>(?: .+)?)$", AlarmSet),
            (r"^(?:qu[eé] alarmas (?:tengo|hay)|(?:mu[eé]strame|dime|lista) (?:mis |las )?alarmas|mis alarmas|cu[aá]ndo (?:es|suena) mi (?:pr[oó]xima )?alarma|tengo alarmas(?: puestas)?)$", AlarmList),
            (r"^(?:cancela|quita|borra|elimina|desactiva) (?:la |las |todas las |mi |mis )?alarmas?$", AlarmCancel),
            (r"^(?:qu[eé] hora es|qu[eé] horas son|me (?:dices|das) la hora|la hora|hora|tienes hora)(?: ahora| ahorita| ya)?$", Time),
            (r"^(?:qu[eé] (?:fecha es|d[ií]a es) hoy|cu[aá]l es la fecha(?: de hoy)?|qu[eé] fecha es(?: hoy)?|la fecha(?: de hoy)?|a qu[eé] estamos(?: hoy)?|a cu[aá]nto estamos(?: hoy)?)$", Date),
            (r"^qu[eé] d[ií]a de la semana es(?: hoy)?$", Weekday),
            (r"^(?:en )?qu[eé] a[nñ]o (?:es|estamos)$", Year),
            (r"^(?:en )?qu[eé] mes (?:es|estamos)$", Month),
            (r"^(?:qu[eé] hora es|qu[eé] horas son|la hora|hora)(?: ahora)? en (?P<p>.+?)(?: ahora)?$", TimeIn),
            (r"^(?:cu[aá]ntos d[ií]as (?:faltan|quedan|hay|son) (?:para|hasta)|cu[aá]nto (?:falta|queda) (?:para|hasta))(?: (?:el|la))? (?P<d>.+)$", Until),
            (r"^(?:cu[aá]ntos d[ií]as (?:han pasado|pasaron|hace) desde|cu[aá]nto (?:tiempo )?(?:ha pasado|hace) desde)(?: (?:el|la))? (?P<d>.+)$", Since),
            (r"^(?:(?:cu[aá]nto es|calcula|cu[aá]nto da) )?(?:la |una )?propina del? (?P<p>.+?)(?: por ciento|%)? (?:sobre|de|para|en) (?P<m>.+)$", Tip),
            (r"^(?:pon(?:me)?|programa|crea|inicia|activa|empieza) (?:un |el )?(?:temporizador|timer|cron[oó]metro|cuenta atr[aá]s)(?: de| para| por)? (?P<t>.+)$", TimerSet),
            (r"^(?:un )?(?:temporizador|timer|cuenta atr[aá]s)(?: de| para)? (?P<t>.+)$", TimerSet),
            (r"^(?:av[ií]same|rec[uú]rdame|dime) en (?P<t>.+)$", TimerSet),
            (r"^cu[aá]nto (?:tiempo )?(?:le )?(?:queda|falta) (?:al|del|en el) (?:temporizador|timer)$", TimerLeft),
            (r"^cu[aá]nto (?:tiempo )?(?:queda|falta)$", TimerLeftBare),
            (r"^(?:cancela|quita|para|det[eé]n|borra|apaga|elimina|anula) (?:el |los |todos los )?(?:temporizador|temporizadores|timer|timers|cron[oó]metro|cuenta atr[aá]s)$", TimerCancel),
            (r"^(?:cu[aá]nta bater[ií]a (?:me )?(?:queda|tengo|hay|tiene)|(?:qu[eé] )?nivel de bater[ií]a(?: tengo| hay)?|c[oó]mo (?:est[aá]|va) la bater[ií]a|cu[aá]nta bater[ií]a|(?:la )?bater[ií]a)$", Battery),
            (r"^(?:se est[aá] cargando|est[aá] cargando|est[aá] enchufad[oa]|est[aá] conectad[oa])(?: (?:el port[aá]til|la computadora|el ordenador|la bater[ií]a|el equipo))?$", Charging),
            (r"^(?:y|y qu[eé] tal|qu[eé] tal|y en|y a)(?: en| a)? (?P<x>.+)$", Follow),
            (r"^(?:(?:cu[aá]nto es|cu[aá]nto son|qu[eé] es|calcula|cu[aá]nto da) )?(?:el )?(?P<e>.+?)$", Calc),
            (r"^(?:(?:convierte|pasa|cambia) |(?:cu[aá]nto (?:es|son) ))?(?P<q>.+?) (?:a|en) (?P<u>.+)$", Convert),
            (r"^cu[aá]nt[oa]s (?P<u>.+?) (?:hay )?(?:en|tiene|tienen) (?P<q>.+)$", Convert),
        ],
        "fr" => &[
            (r"^(?:(?:mets|met|règle|regle|programme|crée|cree|ajoute)(?:-moi| moi)? (?:une |un |l'|le |la )?(?:alarme|réveil|reveil)|alarme|réveil|réveille[- ]moi)(?P<a>(?: .+)?)$", AlarmSet),
            (r"^(?:quelles alarmes (?:ai-je|j'ai|sont réglées)|(?:montre|liste|donne)(?:-moi| moi)? (?:mes |les )?alarmes|mes alarmes|quand (?:sonne|est) (?:mon|ma) (?:prochaine? )?(?:alarme|réveil))$", AlarmList),
            (r"^(?:annule|supprime|enlève|désactive|efface) (?:l'|les |toutes les |mon |mes |le )?(?:alarmes?|réveils?)$", AlarmCancel),
            (r"^(?:quelle heure (?:est-il|il est|est il)|il est quelle heure|l'heure|quelle heure)(?: maintenant)?$", Time),
            (r"^(?:quelle est la date(?: d'aujourd'hui)?|quelle date sommes-nous|on est quel jour|quel jour sommes-nous|nous sommes quel jour|quelle date on est|on est le combien|la date(?: d'aujourd'hui)?)(?: aujourd'hui)?$", Date),
            (r"^(?:quel jour de la semaine (?:sommes-nous|on est|est-on)|on est quel jour de la semaine)(?: aujourd'hui)?$", Weekday),
            (r"^(?:en quelle année (?:sommes-nous|on est)|on est en quelle année)$", Year),
            (r"^(?:en quel mois (?:sommes-nous|on est)|on est en quel mois)$", Month),
            (r"^(?:quelle heure (?:est-il|il est|est il)|il est quelle heure|l'heure|quelle heure)(?: maintenant)? (?:à|a|au|aux|en) (?P<p>.+?)(?: maintenant)?$", TimeIn),
            (r"^(?:combien de jours (?:reste-t-il |restent |il reste |)(?:avant|jusqu'à|jusqu'au)|dans combien de jours (?:c'est|est|sera)|c'est dans combien de jours)(?: (?:le|la))? (?P<d>.+)$", Until),
            (r"^combien de jours (?:se sont écoulés |sont passés |)depuis(?: (?:le|la))? (?P<d>.+)$", Since),
            (r"^(?:(?:combien fait|calcule) )?(?:un |le )?pourboire de (?P<p>.+?)(?: pour cent| %|%)? (?:sur|pour) (?P<m>.+)$", Tip),
            (r"^(?:mets|lance|règle|démarre|programme|crée) (?:un |le )?(?:minuteur|timer|chrono|compte à rebours)(?: de| pour)? (?P<t>.+)$", TimerSet),
            (r"^(?:un )?(?:minuteur|timer|compte à rebours)(?: de| pour)? (?P<t>.+)$", TimerSet),
            (r"^(?:préviens-moi|rappelle-moi|préviens moi|rappelle moi) dans (?P<t>.+)$", TimerSet),
            (r"^(?:combien de temps (?:reste-t-il|il reste|reste)|il reste combien(?: de temps)?) (?:sur|au|pour) (?:le )?(?:minuteur|timer)$", TimerLeft),
            (r"^(?:combien de temps (?:reste-t-il|il reste|reste)|il reste combien(?: de temps)?)$", TimerLeftBare),
            (r"^(?:annule|arrête|supprime|coupe|enlève|stoppe) (?:le |les |tous les )?(?:minuteur|minuteurs|timer|timers|compte à rebours)$", TimerCancel),
            (r"^(?:combien (?:de batterie|de batterie il (?:me )?reste|il reste de batterie)|(?:quel est )?le niveau (?:de la |de )batterie|la batterie est à combien|la batterie|batterie|il me reste combien de batterie)$", Battery),
            (r"^(?:est-ce que )?(?:l'ordinateur |le pc |la batterie |il |l'ordi )?(?:est en charge|est branché|charge|se recharge)$", Charging),
            (r"^(?:et|et pour|et à|et en|et au)(?: à| en)? (?P<x>.+)$", Follow),
            (r"^(?:(?:combien font|combien fait|ça fait combien|calcule|combien) )?(?P<e>.+?)(?: ça fait combien| font combien| fait combien)?$", Calc),
            (r"^(?:(?:convertis|convertir|combien font|combien fait) )?(?P<q>.+?) (?:en|à) (?P<u>.+)$", Convert),
            (r"^combien (?:de |d')(?P<u>.+?) (?:dans|y a-t-il dans|font|fait) (?P<q>.+)$", Convert),
        ],
        "it" => &[
            (r"^(?:(?:imposta|metti|crea|programma|aggiungi|punta) (?:una |la |un'|un )?sveglia|sveglia(?:mi)?)(?P<a>(?: .+)?)$", AlarmSet),
            (r"^(?:che sveglie (?:ho|ci sono)|(?:mostrami|elenca|dimmi) (?:le |tutte le )?(?:mie )?sveglie|le mie sveglie|quando suona la (?:prossima )?sveglia)$", AlarmList),
            (r"^(?:annulla|cancella|elimina|togli|disattiva) (?:la |le |tutte le |la mia |le mie )?svegli[ae]$", AlarmCancel),
            (r"^(?:che ore sono|che ora è|che ora e|mi dici l'ora|l'ora|ora)(?: adesso| ora)?$", Time),
            (r"^(?:che giorno è oggi|qual è la data(?: di oggi)?|che data è(?: oggi)?|quanti ne abbiamo(?: oggi)?|la data(?: di oggi)?)$", Date),
            (r"^che giorno della settimana è(?: oggi)?$", Weekday),
            (r"^(?:in )?che anno (?:è|siamo)$", Year),
            (r"^(?:in )?che mese (?:è|siamo)$", Month),
            (r"^(?:che ore sono|che ora è|che ora e|l'ora)(?: adesso| ora)? (?:a|in|ad) (?P<p>.+?)(?: adesso| ora)?$", TimeIn),
            (r"^(?:quanti giorni (?:mancano|ci sono) (?:a|al|alla|all'|fino a|fino al|prima di)|quanto manca (?:a|al|alla|all'))\s*(?P<d>.+)$", Until),
            (r"^quanti giorni sono passati da(?:l|lla|ll')?\s*(?P<d>.+)$", Since),
            (r"^(?:(?:quanto è|calcola) )?(?:la |una )?mancia del (?P<p>.+?)(?: per cento| percento|%)? su (?P<m>.+)$", Tip),
            (r"^(?:imposta|metti|avvia|fai partire|crea|fammi) (?:un |il )?(?:timer|conto alla rovescia)(?: di| da| per)? (?P<t>.+)$", TimerSet),
            (r"^(?:un )?(?:timer|conto alla rovescia)(?: di| da| per)? (?P<t>.+)$", TimerSet),
            (r"^(?:avvisami|ricordami) tra (?P<t>.+)$", TimerSet),
            (r"^quanto (?:tempo )?manca (?:al|sul|nel) timer$", TimerLeft),
            (r"^quanto (?:tempo )?manca$", TimerLeftBare),
            (r"^(?:annulla|ferma|cancella|elimina|togli|spegni|stoppa) (?:il |i |tutti i )?(?:timer|conto alla rovescia)$", TimerCancel),
            (r"^(?:quanta batteria (?:mi )?(?:resta|rimane|ho|c'è)|(?:qual è il |il )?livello (?:della )?batteria|come sta la batteria|quanta batteria|(?:la )?batteria)$", Battery),
            (r"^(?:il computer |il portatile |la batteria |il pc )?(?:è in carica|si sta caricando|sta caricando|è collegato|è attaccato alla corrente)$", Charging),
            (r"^(?:e|e a|e in|e ad)(?: a| in)? (?P<x>.+)$", Follow),
            (r"^(?:(?:quanto fa|quanto è|calcola|quanto fanno) )?(?:il )?(?P<e>.+?)$", Calc),
            (r"^(?:(?:converti|quanto fanno|quanto sono|quanto fa) )?(?P<q>.+?) (?:in|a) (?P<u>.+)$", Convert),
            (r"^quant[ie] (?P<u>.+?) (?:ci sono )?in (?P<q>.+)$", Convert),
        ],
        "pt-BR" => &[
            (r"^(?:(?:coloca|coloque|põe|ponha|define|defina|cria|crie|programa|programe|ativa|ative) (?:um |o |outro )?(?:alarme|despertador)|alarme|despertador|me acord[ae])(?P<a>(?: .+)?)$", AlarmSet),
            (r"^(?:quais alarmes (?:eu )?tenho|(?:mostra|mostre|lista|liste)(?: os| meus)? alarmes|meus alarmes|quando toca (?:o )?(?:meu )?(?:próximo )?alarme)$", AlarmList),
            (r"^(?:cancela|cancele|apaga|apague|tira|tire|desativa|desative) (?:o |os |todos os |meu |meus )?alarmes?$", AlarmCancel),
            (r"^(?:que horas são|que hora é|que horas sao|me diz as horas|as horas|horas)(?: agora)?$", Time),
            (r"^(?:que dia é hoje|qual é a data(?: de hoje)?|qual a data(?: de hoje)?|que data é hoje|a data(?: de hoje)?|hoje é dia quanto)$", Date),
            (r"^que dia da semana é(?: hoje)?$", Weekday),
            (r"^(?:em )?que ano (?:é|estamos)$", Year),
            (r"^(?:em )?que mês (?:é|estamos)$", Month),
            (r"^(?:que horas são|que hora é|que horas sao)(?: agora)? (?:em|no|na|nos|nas) (?P<p>.+?)(?: agora)?$", TimeIn),
            (r"^(?:quantos dias (?:faltam|tem|restam) (?:para|pro|pra|até)|quanto (?:tempo )?falta (?:para|pro|pra|até))(?: (?:o|a))? (?P<d>.+)$", Until),
            (r"^quantos dias (?:se passaram |passaram |fazem |faz )?desde(?: (?:o|a))? (?P<d>.+)$", Since),
            (r"^(?:(?:quanto é|calcula|calcule) )?(?:a |uma )?gorjeta de (?P<p>.+?)(?: por cento|%)? (?:sobre|de|em) (?P<m>.+)$", Tip),
            (r"^(?:coloca|coloque|põe|ponha|define|defina|inicia|inicie|cria|crie|liga|ligue) (?:um |o )?(?:timer|temporizador|cronômetro|alarme)(?: de| para| por)? (?P<t>.+)$", TimerSet),
            (r"^(?:um )?(?:timer|temporizador)(?: de| para)? (?P<t>.+)$", TimerSet),
            (r"^(?:me avisa|me avise|me lembra|me lembre) (?:em|daqui a) (?P<t>.+)$", TimerSet),
            (r"^quanto (?:tempo )?(?:falta|resta) (?:no|do|para o) (?:timer|temporizador)$", TimerLeft),
            (r"^quanto (?:tempo )?(?:falta|resta)$", TimerLeftBare),
            (r"^(?:cancela|cancele|para|pare|desliga|desligue|apaga|apague|tira|tire) (?:o |os |todos os )?(?:timer|timers|temporizador|temporizadores|cronômetro)$", TimerCancel),
            (r"^(?:quanta bateria (?:eu )?(?:tenho|resta|tem|sobrou)|(?:qual é o |qual o |o )?nível (?:da )?bateria|como está a bateria|quanto de bateria(?: tem| eu tenho)?|(?:a )?bateria)$", Battery),
            (r"^(?:o computador |o notebook |a bateria |o pc )?(?:está carregando|tá carregando|está na tomada|está conectado)$", Charging),
            (r"^(?:e|e em|e no|e na|e pra|e para)(?: em)? (?P<x>.+)$", Follow),
            (r"^(?:(?:quanto é|quanto dá|calcula|calcule|quanto são) )?(?:o )?(?P<e>.+?)$", Calc),
            (r"^(?:(?:converte|converta|quanto é|quanto são|quanto dá) )?(?P<q>.+?) (?:em|para|pra) (?P<u>.+)$", Convert),
            (r"^quant[oa]s (?P<u>.+?) (?:tem|há|cabem) (?:em|num|numa) (?P<q>.+)$", Convert),
        ],
        "hi" => &[
            (r"^(?P<a>.+?) (?:का |के लिए |पर |को )?(?:अलार्म (?:लगाओ|लगा दो|सेट करो|सेट कर दो|लगाइए|लगा दीजिए)|मुझे (?:जगाना|जगा देना|उठा देना))$", AlarmSet),
            (r"^अलार्म (?P<a>.+?) (?:का|के लिए|पर|को) (?:लगाओ|सेट करो|लगा दो)$", AlarmSet),
            (r"^(?:मेरे |कौन से |कितने )?अलार्म (?:कौन से हैं|दिखाओ|बताओ|कितने हैं|लगे हैं)$", AlarmList),
            (r"^(?:सारे |सभी |मेरा |मेरे )?अलार्म (?:हटाओ|रद्द करो|कैंसल करो|हटा दो)$", AlarmCancel),
            (r"^(?:अभी )?(?:क्या|कितना) (?:टाइम|समय|वक़्त|वक्त) (?:हुआ|हो गया|है|हुआ है)(?: है)?$", Time),
            (r"^(?:अभी )?कितने बजे (?:हैं|है)$", Time),
            (r"^(?:अभी का )?(?:समय|टाइम)(?: क्या है)?$", Time),
            (r"^आज (?:कौन सी|क्या|कितनी) (?:तारीख|तारीख़|डेट) (?:है|हैं)$", Date),
            (r"^आज (?:कौन सा|क्या) (?:दिन|वार) (?:है|हैं)$", Weekday),
            (r"^(?P<p>.+?) में (?:अभी )?(?:क्या|कितना) (?:टाइम|समय) (?:हुआ|हो गया|है)(?: है)?$", TimeIn),
            (r"^(?P<p>.+?) में (?:अभी )?कितने बजे (?:हैं|है)$", TimeIn),
            (r"^(?P<d>.+?) (?:में|तक|आने में) (?:और )?(?:कितने) दिन (?:बचे|बाकी|बाक़ी|रह गए|हैं)(?: हैं| है)?$", Until),
            (r"^(?P<b>.+?) का (?P<a>.+?) (?:प्रतिशत|परसेंट|%) (?:कितना|क्या) (?:होता|है|होगा)(?: है)?$", PercentOf),
            (r"^(?P<t>.+?) का टाइमर (?:लगाओ|लगा दो|सेट करो|शुरू करो|लगाइए|सेट कर दो|लगा दीजिए)$", TimerSet),
            (r"^टाइमर (?P<t>.+?) (?:का|के लिए) (?:लगाओ|सेट करो|लगा दो)$", TimerSet),
            (r"^टाइमर में (?:कितना|कितने) (?:समय|टाइम|मिनट) (?:बचा|बाकी|बाक़ी) है$", TimerLeft),
            (r"^(?:कितना|कितने) (?:समय|टाइम|मिनट) (?:बचा|बाकी|बाक़ी) है$", TimerLeftBare),
            (r"^टाइमर (?:बंद करो|रद्द करो|हटाओ|कैंसल करो|बंद कर दो|कैंसिल करो)$", TimerCancel),
            (r"^(?:बैटरी|बैट्री) (?:कितनी|कितना) (?:है|बची है|बाकी है|बाक़ी है)$", Battery),
            (r"^कितनी (?:बैटरी|बैट्री) (?:है|बची है|बाकी है)$", Battery),
            (r"^(?:क्या )?(?:लैपटॉप |कंप्यूटर |बैटरी )?चार्ज हो (?:रहा|रही) है$", Charging),
            (r"^(?:और )?(?P<x>.+?) (?:में|का)$", Follow),
            (r"^(?P<e>.+?) (?:कितना|कितने|क्या) (?:होता|होते|हुआ|होगा|है)(?: है| हैं)?$", Calc),
            (r"^(?P<q>.+?) (?:में|मे) (?:कितने|कितना|कितनी) (?P<u>.+?) (?:होते|होता|होती) (?:हैं|है)$", Convert),
        ],
        "ja" => &[
            (r"^(?P<a>.+?)(?:に|で)?(?:アラーム(?:を)?(?:セット|かけて|設定|鳴らして)(?:して)?(?:ください)?|起こして(?:ください)?)$", AlarmSet),
            (r"^アラーム(?:を)?(?P<a>.+?)(?:に|で)(?:セット|設定)(?:して)?$", AlarmSet),
            (r"^(?:アラーム(?:の)?(?:一覧|リスト)|(?:今の|設定した)?アラーム(?:は)?(?:何|なに|いくつ)(?:が)?(?:ある)?(?:の)?(?:ですか)?|次のアラームは(?:何時)?(?:ですか)?)$", AlarmList),
            (r"^(?:全部の|すべての)?アラーム(?:を)?(?:キャンセル|削除|解除)(?:して)?$", AlarmCancel),
            (r"^(?:今|いま)?(?:何時|なんじ)(?:ですか|だ|かな|でしょう)?$", Time),
            (r"^(?:今の|現在の)?(?:時間|時刻)(?:は)?$", Time),
            (r"^(?:今日|きょう)(?:は)?(?:何日|なんにち|何月何日)(?:ですか|だっけ)?$", Date),
            (r"^(?:今日の)?日付(?:は)?$", Date),
            (r"^(?:今日|きょう)(?:は)?(?:何曜日|なんようび)(?:ですか|だっけ)?$", Weekday),
            (r"^(?:今年は)?(?:何年|なんねん)(?:ですか)?$", Year),
            (r"^(?P<p>.+?)(?:は|の|では|って)(?:今|いま)?(?:何時|なんじ|時間|現在時刻)(?:ですか|は)?$", TimeIn),
            (r"^(?P<d>.+?)まで(?:あと)?(?:何日|なんにち)(?:ですか|ある)?$", Until),
            (r"^(?P<d>.+?)から(?:何日|なんにち)(?:経った|たった|経ちました|経つ)?(?:ですか|か)?$", Since),
            (r"^(?P<b>.+?)の(?P<a>.+?)(?:パーセント|%|％)(?:は)?(?:いくつ|何|なん|いくら)?(?:ですか)?$", PercentOf),
            (r"^(?P<t>.+?)(?:の)?タイマー(?:を)?(?:セット|かけて|設定|スタート|お願い)?(?:して)?$", TimerSet),
            (r"^タイマー(?:を)?(?P<t>.+?)(?:に|で)?(?:セット|設定)(?:して)?$", TimerSet),
            (r"^タイマー(?:は|の)?(?:あと|残り)?(?:何分|どのくらい|どれくらい|残り)(?:時間)?(?:ですか)?$", TimerLeft),
            (r"^(?:あと|残り)(?:何分|どのくらい|どれくらい)(?:ですか)?$", TimerLeftBare),
            (r"^タイマー(?:を)?(?:キャンセル|止めて|とめて|消して|解除|ストップ|オフ)(?:して)?$", TimerCancel),
            (r"^(?:バッテリー|電池)(?:は|の)?(?:残り|残量)?(?:は)?(?:どのくらい|どれくらい|何パーセント|いくつ)?(?:ですか)?$", Battery),
            (r"^(?:今)?(?:充電中|充電されて(?:いる|る|います)|充電して(?:いる|る|います))(?:ですか|か)?$", Charging),
            (r"^(?:じゃあ|では|なら)?(?P<x>.+?)(?:は|では)$", Follow),
            (r"^(?P<e>.+?)(?:は)?(?:いくつ|何|なん|いくら)(?:ですか)?$", Calc),
            (r"^(?P<q>.+?)は(?:何|なん)(?P<u>.+?)(?:ですか)?$", Convert),
            (r"^(?P<q>.+?)を(?P<u>.+?)に(?:変換|換算)(?:して)?$", Convert),
        ],
        "zh" => &[
            (r"^(?:帮我)?(?:设|设置|定|订)(?:个|一个)?(?P<a>.+?)(?:的)?(?:闹钟|闹铃)$", AlarmSet),
            (r"^(?P<a>.+?)(?:叫醒我|叫我起床)$", AlarmSet),
            (r"^(?:设|设置|定)(?:一个)?闹钟(?P<a>.+)$", AlarmSet),
            (r"^(?:我(?:有|设了)(?:哪些|什么|几个)闹钟|(?:查看|显示|列出)(?:我的|所有)?闹钟|我的闹钟|下一个闹钟(?:是)?(?:几点)?)$", AlarmList),
            (r"^(?:取消|删除)(?:所有|全部|我的)?(?:的)?闹钟$", AlarmCancel),
            (r"^(?:现在)?(?:几点|幾點)(?:了|钟)?(?:了)?$", Time),
            (r"^(?:现在)?(?:什么时间|几点钟|时间)$", Time),
            (r"^(?:今天)?(?:是)?(?:几号|几月几号|几月几日|什么日期)$", Date),
            (r"^今天(?:是)?(?:星期几|礼拜几|周几)$", Weekday),
            (r"^(?:今年)?(?:是)?(?:哪一年|几几年|哪年)$", Year),
            (r"^(?P<p>.+?)(?:现在)?(?:是)?(?:几点|几点了|几点钟|什么时间)$", TimeIn),
            (r"^(?:离|距离|到)(?P<d>.+?)还有(?:几|多少)天$", Until),
            (r"^(?P<d>.+?)(?:到现在)?(?:已经)?(?:过了|有)(?:几|多少)天(?:了)?$", Since),
            (r"^(?P<b>.+?)的百分之(?P<a>.+?)是多少$", PercentOf),
            (r"^(?P<b>.+?)的(?P<a>.+?)(?:%|％)是多少$", PercentOf),
            (r"^(?:设|设置|定|开|开始)(?:一个)?(?P<t>.+?)的?(?:计时器|定时器|倒计时)$", TimerSet),
            (r"^(?:计时|倒计时|定时)(?P<t>.+)$", TimerSet),
            (r"^(?:计时器|定时器|倒计时)还(?:剩|有)(?:多少时间|多久|几分钟)$", TimerLeft),
            (r"^还(?:剩|有)(?:多少时间|多久|几分钟)$", TimerLeftBare),
            (r"^(?:取消|关掉|停止|关闭)(?:计时器|定时器|倒计时)$", TimerCancel),
            (r"^(?:电池|电量)(?:还)?(?:剩|有)?(?:多少|百分之几)(?:电)?$", Battery),
            (r"^还有多少电$", Battery),
            (r"^(?:电脑)?(?:在|正在)充电吗$", Charging),
            (r"^(?:那)?(?P<x>.+?)呢$", Follow),
            (r"^(?P<e>.+?)(?:等于|是)(?:多少|几)$", Calc),
            (r"^(?P<q>.+?)(?:等于|是|合)(?:多少|几)(?P<u>.+)$", Convert),
            (r"^把(?P<q>.+?)(?:换算成|转换成|换成)(?P<u>.+)$", Convert),
        ],
        _ => &[],
    }
}

fn compiled(code: &str) -> &'static [(Regex, K)] {
    static ALL: OnceLock<Vec<(&'static str, Vec<(Regex, K)>)>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        crate::lang::LANGUAGES
            .iter()
            .map(|l| (l.code, rules(l.code).iter().filter_map(|(p, k)| Regex::new(p).ok().map(|r| (r, *k))).collect()))
            .collect()
    });
    all.iter().find(|(c, _)| *c == code).map(|(_, r)| r.as_slice()).unwrap_or(&[])
}

/// What came before, for a follow-up, and whether a timer runs.
pub struct Ctx<'a> {
    pub code: &'a str,
    pub timer_running: bool,
    /// The exact answer Pano just gave, if the last thing Pano said was one.
    pub last: Option<&'a Ask>,
}

/// The sentence as one of the exact answers, or None.
pub fn parse(text: &str, cx: &Ctx) -> Option<Ask> {
    let t = prep(cx.code, text);
    if t.is_empty() || t.chars().count() > 160 {
        return None;
    }
    for (re, k) in compiled(cx.code) {
        let Some(c) = re.captures(&t) else { continue };
        let g = |n: &str| c.name(n).map(|m| m.as_str().trim()).unwrap_or("");
        let ask = match k {
            K::Time => Some(Ask::Time),
            K::Date => Some(Ask::Date),
            K::Weekday => Some(Ask::Weekday),
            K::Year => Some(Ask::Year),
            K::Month => Some(Ask::Month),
            K::TimeIn => place(cx.code, g("p")).map(|(z, p)| Ask::TimeIn(z, p)),
            K::Until => dates::target(cx.code, g("d")).map(|d| Ask::Until(d, g("d").to_string())),
            K::Since => dates::target(cx.code, g("d")).filter(|d| !matches!(d, dates::Target::Clock(_))).map(|d| Ask::Since(d, g("d").to_string())),
            K::Calc => math::eval(cx.code, g("e")).map(Ask::Calc),
            K::PercentOf => match (percent_value(cx.code, g("a")), plain(cx.code, g("b"))) {
                (Some(a), Some(b)) => Some(Ask::Calc(a / 100.0 * b)),
                _ => None,
            },
            K::PercentWhat => match (plain(cx.code, g("a")), plain(cx.code, g("b"))) {
                (Some(a), Some(b)) if b != 0.0 => Some(Ask::Percent(a / b * 100.0)),
                _ => None,
            },
            K::Tip => match (percent_value(cx.code, g("p")), money(cx.code, g("m"))) {
                (Some(p), Some((m, sym))) if (0.0..=100.0).contains(&p) && m > 0.0 => Some(Ask::Tip { pct: p, amount: m, symbol: sym }),
                _ => None,
            },
            K::Convert => convert(cx.code, g("q"), g("u")),
            K::TimerSet => duration(cx.code, g("t")).map(|s| Ask::TimerSet(Duration::from_secs(s))),
            K::TimerLeft => Some(Ask::TimerLeft),
            K::TimerLeftBare => cx.timer_running.then_some(Ask::TimerLeft),
            K::TimerCancel => Some(Ask::TimerCancel),
            K::AlarmSet => crate::clock::parse::said(cx.code, g("a")).map(Ask::AlarmSet),
            K::AlarmList => Some(Ask::AlarmList),
            K::AlarmCancel => Some(Ask::AlarmCancel),
            K::Battery => Some(Ask::Battery),
            K::Charging => Some(Ask::Charging),
            K::Follow => follow(cx, g("x")),
        };
        if ask.is_some() {
            return ask;
        }
    }
    None
}

/// The sentence ready for the patterns: lower case, without the punctuation speech recognition
/// adds, the curly apostrophes made plain, and the words said around a request ("hey Pano",
/// "can you tell me", "please") taken off its ends.
pub fn prep(code: &str, text: &str) -> String {
    let mut t = text.trim().to_lowercase().replace(['\u{2019}', '\u{2018}', '`'], "'");
    t = t.replace(['?', '!', '¿', '¡', '？', '！', '。', '、', '，', '।', '"', '“', '”', '«', '»', '…'], " ");
    // Points and commas that end a phrase, not those inside a number.
    let chars: Vec<char> = t.chars().collect();
    let mut s = String::with_capacity(t.len());
    for (i, c) in chars.iter().enumerate() {
        let digit_after = chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
        let digit_before = i > 0 && chars[i - 1].is_ascii_digit();
        if (*c == '.' || *c == ',') && !(digit_after && digit_before) {
            s.push(' ');
        } else {
            s.push(*c);
        }
    }
    let mut t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let spaced = !matches!(code, "ja" | "zh");
    let (pre, post) = around(code);
    loop {
        let before = t.clone();
        for p in pre {
            if let Some(r) = t.strip_prefix(p) {
                if !spaced || r.is_empty() || r.starts_with(' ') {
                    t = r.trim_start().to_string();
                }
            }
        }
        for p in post {
            if let Some(r) = t.strip_suffix(p) {
                if !spaced || r.is_empty() || r.ends_with(' ') {
                    t = r.trim_end().to_string();
                }
            }
        }
        if t == before {
            break;
        }
    }
    t
}

/// Words said before and after a request that don't change it.
fn around(code: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match code {
        "en" => (
            &[
                "hey pano", "hi pano", "ok pano", "okay pano", "hey panoram", "pano", "panoram", "piano", "pono", "panno", "hey", "hi", "ok", "okay", "so", "um", "uh",
                "please", "quick question", "can you please tell me", "could you please tell me", "can you tell me", "could you tell me",
                "would you tell me", "tell me", "do you know", "do you know what", "i want to know", "i'd like to know", "i need to know", "can you",
                "could you", "would you", "will you", "and now",
            ],
            &["please", "pano", "thanks", "thank you", "for me", "real quick", "quickly"],
        ),
        "es" => (
            &["oye pano", "hola pano", "pano", "oye", "hola", "por favor", "dime", "me dices", "me puedes decir", "puedes decirme", "podrías decirme", "sabes", "puedes", "podrías", "me"],
            &["por favor", "pano", "gracias"],
        ),
        "fr" => (
            &["dis pano", "salut pano", "pano", "dis-moi", "dis moi", "dites-moi", "dites moi", "dis", "hé", "eh", "salut", "ok", "est-ce que tu peux me dire", "tu peux me dire", "peux-tu me dire", "tu sais", "s'il te plaît", "s'il vous plaît", "tu peux", "peux-tu"],
            &["s'il te plaît", "s'il vous plaît", "stp", "pano", "merci"],
        ),
        "it" => (
            &["ehi pano", "ciao pano", "pano", "ehi", "ciao", "dimmi", "mi dici", "mi sai dire", "puoi dirmi", "sai", "per favore", "ok", "puoi"],
            &["per favore", "pano", "grazie"],
        ),
        "pt-BR" => (
            &["ei pano", "oi pano", "pano", "ei", "oi", "olá", "me diz", "me diga", "você sabe", "pode me dizer", "sabe", "por favor", "ok", "você pode", "pode"],
            &["por favor", "pano", "obrigado", "obrigada"],
        ),
        "hi" => (&["अरे पानो", "पानो", "pano", "अरे", "ज़रा", "जरा", "प्लीज़", "प्लीज", "कृपया", "मुझे बताओ", "बताओ", "बताइए"], &["बताओ", "बताइए", "बताना", "प्लीज़", "प्लीज", "पानो", "जी", "ज़रा", "जरा"]),
        "ja" => (&["ねえパノ", "パノ", "pano", "ねえ", "あの", "えっと"], &["を教えてください", "を教えて", "教えてください", "教えて", "ください", "お願いします", "お願い", "パノ"]),
        "zh" => (&["嘿帕诺", "帕诺", "pano", "嘿", "喂", "请问", "请", "你知道", "告诉我", "帮我"], &["谢谢", "呀", "啊", "吧"]),
        _ => (&[], &[]),
    }
}

/// A place said in this language, as its zone and as it's to be said back ("tokyo" is "Tokyo").
fn place(code: &str, p: &str) -> Option<(zones::Zone, String)> {
    let mut p = p.trim();
    for end in [" time", " right now", " now", " ahora", " maintenant", " adesso", " agora"] {
        p = p.strip_suffix(end).unwrap_or(p).trim();
    }
    if code == "en" {
        p = p.strip_prefix("the ").filter(|r| !r.is_empty() && !["uk", "netherlands"].contains(r)).unwrap_or(p);
    }
    let z = zones::find(p)?;
    Some((z, title(p)))
}

/// Each word's first letter in capitals, but the small words between ("Nueva York", "Rio de
/// Janeiro", "UTC+3"); as it is in scripts without capitals.
pub fn title(s: &str) -> String {
    const SMALL: &[&str] = &["de", "del", "da", "do", "di", "la", "le", "les", "el", "of", "the", "and", "y", "e", "et", "à", "a"];
    let short_caps = ["uk", "us", "utc", "gmt", "nyc", "uae", "la", "et", "ct", "mt", "pt", "est", "edt", "cst", "cdt", "mst", "mdt", "pst", "pdt", "bst", "cet", "jst", "aest"];
    s.split(' ')
        .enumerate()
        .map(|(i, w)| {
            if short_caps.contains(&w) || w.starts_with("utc") || w.starts_with("gmt") {
                return w.to_uppercase();
            }
            if i > 0 && SMALL.contains(&w) {
                return w.to_string();
            }
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A number alone, or a sum ("20", "twenty", "2 plus 3").
fn plain(code: &str, s: &str) -> Option<f64> {
    num::number(code, s).or_else(|| math::eval(code, s))
}

/// "20", "20%", "20 percent", "veinte por ciento", "百分之二十".
fn percent_value(code: &str, s: &str) -> Option<f64> {
    let mut s = s.trim();
    for end in ["%", "％", " percent", " per cent", " por ciento", " pour cent", " per cento", " percento", " por cento", " प्रतिशत", " परसेंट", "パーセント"] {
        s = s.strip_suffix(end).unwrap_or(s).trim();
    }
    s = s.strip_prefix("百分之").unwrap_or(s);
    num::number(code, s)
}

/// An amount of money: the number, and the currency's sign when one was said.
fn money(code: &str, s: &str) -> Option<(f64, Option<&'static str>)> {
    let s = s.trim();
    const SIGNS: &[(&str, &str)] = &[("r$", "R$"), ("$", "$"), ("€", "€"), ("£", "£"), ("¥", "¥"), ("₹", "₹")];
    const WORDS: &[(&str, &str)] = &[
        ("dollars", "$"), ("dollar", "$"), ("bucks", "$"), ("euros", "€"), ("euro", "€"), ("pounds", "£"), ("quid", "£"), ("dólares", "$"),
        ("dólar", "$"), ("libras", "£"), ("reais", "R$"), ("real", "R$"), ("rupees", "₹"), ("rupias", "₹"), ("roupies", "₹"), ("yen", "¥"),
    ];
    for (sign, out) in SIGNS {
        if let Some(r) = s.strip_prefix(sign).or_else(|| s.strip_suffix(sign)) {
            return num::number(code, r.trim()).map(|v| (v, Some(*out)));
        }
    }
    for (w, out) in WORDS {
        if let Some(r) = s.strip_suffix(w).filter(|r| r.ends_with(' ')) {
            return num::number(code, r.trim()).map(|v| (v, Some(*out)));
        }
    }
    num::number(code, s).map(|v| (v, None))
}

/// "5 miles" / "a mile" / "100°f" / "5マイル" / "華氏100度": the number and what's said for its
/// unit, split where the rest names a unit.
fn quantity(code: &str, q: &str) -> Option<(f64, String)> {
    let q = q.trim();
    // Units said before the number in Japanese and Mandarin ("華氏100度", "時速100キロ").
    for (lead, tail, unit) in [("華氏", "度", "華氏"), ("摂氏", "度", "摂氏"), ("時速", "キロ", "時速キロ"), ("時速", "キロメートル", "時速キロ"), ("時速", "マイル", "時速マイル"), ("秒速", "メートル", "秒速メートル")] {
        if let Some(n) = q.strip_prefix(lead).and_then(|r| r.strip_suffix(tail)) {
            return num::number(code, n).map(|v| (v, unit.to_string()));
        }
    }
    let one = |w: &str| match (code, w) {
        ("en", "a" | "an" | "one") | ("it", "un'") => Some(1.0),
        _ => num::number(code, w),
    };
    if matches!(code, "ja" | "zh") {
        let chars: Vec<(usize, char)> = q.char_indices().collect();
        for (i, _) in chars.iter().rev() {
            let (n, u) = q.split_at(*i);
            if n.is_empty() {
                continue;
            }
            if let Some(v) = num::number(code, n) {
                if !units::named(u).is_empty() {
                    return Some((v, u.to_string()));
                }
            }
        }
        return None;
    }
    let words: Vec<&str> = q.split(' ').collect();
    for k in 1..words.len() {
        let (n, u) = (words[..k].join(" "), words[k..].join(" "));
        if let Some(v) = one(&n) {
            if !units::named(&u).is_empty() {
                return Some((v, u));
            }
        }
    }
    // Written together: "5km", "100°f", "2.5kg".
    let split = q.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',' || c == '-'))?;
    let (n, u) = q.split_at(split);
    let v = num::number(code, n)?;
    (!units::named(u.trim()).is_empty()).then(|| (v, u.trim().to_string()))
}

fn convert(code: &str, q: &str, u: &str) -> Option<Ask> {
    let (n, from) = quantity(code, q)?;
    let u = u.trim().trim_start_matches("degrees ").trim();
    let (a, b) = units::pair(&from, u)?;
    Some(Ask::Convert { n, from: a, to: b })
}

/// A length of time for a timer, in seconds.
pub fn duration(code: &str, s: &str) -> Option<u64> {
    let secs = match code {
        "ja" | "zh" => cjk_duration(code, s)?,
        _ => spaced_duration(code, s)?,
    };
    (secs > 0.0).then(|| secs.round() as u64).filter(|s| *s > 0)
}

fn spaced_duration(code: &str, s: &str) -> Option<f64> {
    // "5-minute": a number and its unit joined.
    let s = s.replace('-', " ");
    let words: Vec<&str> = s.split_whitespace().collect();
    let unit = |w: &str| -> Option<f64> {
        Some(match (code, w) {
            ("en", "second" | "seconds" | "sec" | "secs") => 1.0,
            ("en", "minute" | "minutes" | "min" | "mins") => 60.0,
            ("en", "hour" | "hours" | "hr" | "hrs") => 3600.0,
            ("es" | "pt-BR", "segundo" | "segundos") => 1.0,
            ("es" | "pt-BR", "minuto" | "minutos") => 60.0,
            ("es" | "pt-BR", "hora" | "horas") => 3600.0,
            ("fr", "seconde" | "secondes" | "s") => 1.0,
            ("fr", "minute" | "minutes" | "min") => 60.0,
            ("fr", "heure" | "heures" | "h") => 3600.0,
            ("it", "secondo" | "secondi") => 1.0,
            ("it", "minuto" | "minuti") => 60.0,
            ("it", "ora" | "ore") => 3600.0,
            ("hi", "सेकंड" | "सेकेंड") => 1.0,
            ("hi", "मिनट") => 60.0,
            ("hi", "घंटा" | "घंटे" | "घंटों") => 3600.0,
            _ => return None,
        })
    };
    let (lead, halves, joins): (&[(&str, f64)], &[&str], &[&str]) = match code {
        "en" => (&[("half an hour", 1800.0), ("half hour", 1800.0), ("a half hour", 1800.0), ("half a minute", 30.0), ("a quarter of an hour", 900.0), ("quarter of an hour", 900.0), ("a quarter hour", 900.0)], &["and a half"], &["and"]),
        "es" => (&[("media hora", 1800.0), ("medio minuto", 30.0), ("un cuarto de hora", 900.0), ("cuarto de hora", 900.0)], &["y media", "y medio"], &["y"]),
        "fr" => (&[("une demi heure", 1800.0), ("demi heure", 1800.0), ("une demi minute", 30.0), ("un quart d'heure", 900.0), ("quart d'heure", 900.0)], &["et demie", "et demi"], &["et"]),
        "it" => (&[("mezz'ora", 1800.0), ("mezzora", 1800.0), ("mezza ora", 1800.0), ("mezzo minuto", 30.0), ("un quarto d'ora", 900.0), ("quarto d'ora", 900.0)], &["e mezza", "e mezzo"], &["e"]),
        "pt-BR" => (&[("meia hora", 1800.0), ("meio minuto", 30.0), ("um quarto de hora", 900.0)], &["e meia", "e meio"], &["e"]),
        "hi" => (&[("आधा घंटा", 1800.0), ("आधे घंटे", 1800.0)], &[], &["और"]),
        _ => (&[], &[], &[]),
    };
    let starts = |i: usize, phrase: &str| -> Option<usize> {
        let p: Vec<&str> = phrase.split(' ').collect();
        (words.len() >= i + p.len() && words[i..i + p.len()] == p[..]).then_some(p.len())
    };
    let (mut total, mut i, mut any) = (0.0, 0usize, false);
    'next: while i < words.len() {
        if any {
            if let Some(n) = joins.iter().find_map(|j| starts(i, j)) {
                i += n;
            }
        }
        for (p, v) in lead {
            if let Some(n) = starts(i, p) {
                total += v;
                i += n;
                any = true;
                continue 'next;
            }
        }
        // The longest run of words that reads as a number, then its unit.
        for j in (i + 1..words.len()).rev() {
            let n = words[i..j].join(" ");
            let v = match (code, n.as_str()) {
                ("en", "a" | "an") | ("it", "un'") => Some(1.0),
                _ => num::number(code, &n),
            };
            let (Some(v), Some(u)) = (v, unit(words[j])) else { continue };
            total += v * u;
            i = j + 1;
            any = true;
            if let Some(n) = halves.iter().find_map(|h| starts(i, h)) {
                total += u / 2.0;
                i += n;
            }
            continue 'next;
        }
        return None;
    }
    any.then_some(total)
}

/// "5分", "1時間30分", "一个半小时", "半小时", "30秒", "1分半".
fn cjk_duration(code: &str, s: &str) -> Option<f64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        let n = r"[0-9.〇零一二两兩三四五六七八九十百千]+";
        Regex::new(&format!(
            r"^(?:(?P<half_h>半)(?:個|个)?(?:時間|小时|小時|钟头|鐘頭)|(?P<h>{n})(?:個|个)?(?P<hh>半)?(?:時間|小时|小時|钟头|鐘頭)(?P<h2>半)?)?(?:(?P<m>{n})(?:分钟|分鐘|分間|分)(?P<mh>半)?(?:钟)?)?(?:(?P<s>{n})(?:秒钟|秒鐘|秒間|秒))?$"
        ))
        .expect("pattern")
    });
    let c = re.captures(s.trim())?;
    let n = |g: &str| c.name(g).and_then(|m| num::number(code, m.as_str()));
    let mut total = 0.0;
    if c.name("half_h").is_some() {
        total += 1800.0;
    }
    if let Some(h) = n("h") {
        total += h * 3600.0;
        if c.name("hh").is_some() || c.name("h2").is_some() {
            total += 1800.0;
        }
    }
    if let Some(m) = n("m") {
        total += m * 60.0;
        if c.name("mh").is_some() {
            total += 30.0;
        }
    }
    if let Some(sec) = n("s") {
        total += sec;
    }
    (total > 0.0).then_some(total)
}

/// "And in Tokyo?" after the time; "and in feet?" or "and 10 miles?" after a conversion; "and
/// New Year's?" after days until something.
fn follow(cx: &Ctx, x: &str) -> Option<Ask> {
    let last = cx.last?;
    match last {
        Ask::Time | Ask::TimeIn(..) => place(cx.code, x).map(|(z, p)| Ask::TimeIn(z, p)),
        Ask::Convert { n, from, to } => {
            // A unit to give it in, or another amount of the same thing.
            if let Some((a, b)) = units::pair(from.aliases[0], x) {
                debug_assert_eq!(a.id, from.id);
                return Some(Ask::Convert { n: *n, from: a, to: b });
            }
            let (v, unit) = quantity(cx.code, x)?;
            let (a, b) = units::pair(&unit, to.aliases[0])?;
            Some(Ask::Convert { n: v, from: a, to: b })
        }
        Ask::Until(..) => dates::target(cx.code, x).map(|d| Ask::Until(d, x.to_string())),
        Ask::Since(..) => dates::target(cx.code, x).filter(|d| !matches!(d, dates::Target::Clock(_))).map(|d| Ask::Since(d, x.to_string())),
        _ => None,
    }
}
