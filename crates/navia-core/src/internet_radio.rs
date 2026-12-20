//! the server's internet radio stations, grouped for the Radio page: stations named "Group – Station" that share
//! the group's name, then stations that share a homepage, then the rest.

/// one group of stations, in the order the server listed them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationGroup {
    /// the shared name prefix or homepage host. `None` for the stations that share nothing.
    pub name: Option<String>,
    /// the homepage every station in the group has, when they all have the same one.
    pub home_page_url: Option<String>,
    /// indexes into the list given.
    pub members: Vec<usize>,
    /// each member's name within the group: the part after a shared prefix, else its whole name.
    pub short_names: Vec<String>,
}

const NAME_SEPARATORS: [&str; 5] = [" – ", " — ", " - ", ": ", " | "];

/// "Group – Station" as its two parts.
pub fn split_name(name: &str) -> Option<(&str, &str)> {
    NAME_SEPARATORS.iter().find_map(|sep| {
        let (prefix, rest) = name.split_once(sep)?;
        let (prefix, rest) = (prefix.trim(), rest.trim());
        (!prefix.is_empty() && !rest.is_empty()).then_some((prefix, rest))
    })
}

/// a homepage's host without `www.`, for naming a group and showing where a station lives.
pub fn host(url: &str) -> Option<String> {
    let host = reqwest::Url::parse(url.trim()).ok()?.host_str()?.to_string();
    Some(host.strip_prefix("www.").map(str::to_string).unwrap_or(host))
}

/// `stations` are (name, homepage) pairs. a group needs two or more stations.
pub fn group(stations: &[(&str, Option<&str>)]) -> Vec<StationGroup> {
    let mut by_prefix: Vec<(String, Vec<usize>)> = Vec::new();
    let mut loose: Vec<usize> = Vec::new();
    for (i, (name, _)) in stations.iter().enumerate() {
        match split_name(name).map(|(p, _)| p.to_lowercase()) {
            Some(prefix) => match by_prefix.iter_mut().find(|(p, _)| *p == prefix) {
                Some((_, members)) => members.push(i),
                None => by_prefix.push((prefix, vec![i])),
            },
            None => loose.push(i),
        }
    }
    let mut groups: Vec<(usize, StationGroup)> = Vec::new();
    for (_, members) in by_prefix {
        if members.len() < 2 {
            loose.extend(members);
            continue;
        }
        let name = split_name(stations[members[0]].0).map(|(p, _)| p.to_string());
        let short_names = members.iter().map(|&i| split_name(stations[i].0).map_or(stations[i].0, |(_, r)| r).to_string()).collect();
        groups.push((members[0], StationGroup { name, home_page_url: shared_home(stations, &members), members, short_names }));
    }
    loose.sort_unstable();
    let mut by_host: Vec<(String, Vec<usize>)> = Vec::new();
    let mut rest: Vec<usize> = Vec::new();
    for i in loose {
        match stations[i].1.and_then(host) {
            Some(h) => match by_host.iter_mut().find(|(k, _)| *k == h) {
                Some((_, members)) => members.push(i),
                None => by_host.push((h, vec![i])),
            },
            None => rest.push(i),
        }
    }
    for (h, members) in by_host {
        if members.len() < 2 {
            rest.extend(members);
            continue;
        }
        let short_names = members.iter().map(|&i| stations[i].0.to_string()).collect();
        groups.push((members[0], StationGroup { name: Some(h), home_page_url: shared_home(stations, &members), members, short_names }));
    }
    groups.sort_by_key(|(first, _)| *first);
    let mut out: Vec<StationGroup> = groups.into_iter().map(|(_, g)| g).collect();
    if !rest.is_empty() {
        rest.sort_unstable();
        let short_names = rest.iter().map(|&i| stations[i].0.to_string()).collect();
        out.push(StationGroup { name: None, home_page_url: None, members: rest, short_names });
    }
    out
}

fn shared_home(stations: &[(&str, Option<&str>)], members: &[usize]) -> Option<String> {
    let first = stations[members[0]].1?.trim();
    members.iter().all(|&i| stations[i].1.map(str::trim) == Some(first)).then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stations_group_by_shared_prefix_then_homepage() {
        let list = [
            ("Lofi Girl", Some("https://www.lofigirl.example/")),
            ("City FM – Rock", Some("https://city.example")),
            ("Jazz One", Some("https://www.jazz.example/one")),
            ("City FM – Pop", Some("https://city.example")),
            ("Solo – Only", None),
            ("Jazz Two", Some("https://jazz.example/two")),
            ("city fm - Talk", Some("https://other.example")),
        ];
        let groups = group(&list);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].name.as_deref(), Some("City FM"));
        assert_eq!(groups[0].members, [1, 3, 6]);
        assert_eq!(groups[0].short_names, ["Rock", "Pop", "Talk"]);
        assert_eq!(groups[0].home_page_url, None);
        assert_eq!(groups[1].name.as_deref(), Some("jazz.example"));
        assert_eq!(groups[1].members, [2, 5]);
        assert_eq!(groups[1].short_names, ["Jazz One", "Jazz Two"]);
        assert_eq!(groups[2].name, None);
        assert_eq!(groups[2].members, [0, 4]);
        assert_eq!(groups[2].short_names, ["Lofi Girl", "Solo – Only"]);
    }

    #[test]
    fn a_shared_homepage_is_kept_for_the_group() {
        let list = [("A – 1", Some("https://a.example/")), ("A – 2", Some("https://a.example/"))];
        let groups = group(&list);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].home_page_url.as_deref(), Some("https://a.example/"));
        assert_eq!(host("https://www.a.example/x").as_deref(), Some("a.example"));
    }
}
